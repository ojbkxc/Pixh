//! Real bounded multi-agent execution pool for up to 6 concurrent team tasks.
//! Uses Tokio semaphore-bounded tasks, per-task `Cancellation`, FIFO queuing
//! with backpressure, per-resource write-lock exclusion and explicit review.
//! This is a standalone rehearsal pool, not CatalogActor-backed product execution.
//! Restored snapshots are read-only display records, never dispatch authority.
//! No automatic retry of failed/unknown tasks.
use pixh_provider::{
    Event, FinishReason, Usage,
    profile::{ProfileError, ProviderProfile},
    transport::{Cancellation, Delivery, Transport},
};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Semaphore;

pub const DEFAULT_TEAM_CONCURRENCY: usize = 6;
pub const MAX_TEAM_CONCURRENCY: usize = 6;
const DEFAULT_MAX_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_TASK_RECORDS: usize = 10_000;
const MAX_PROMPT_BYTES: usize = 1024 * 1024;
const MAX_LABEL_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TeamPoolConfig {
    pub max_concurrency: usize,
    pub max_queue: usize,
    pub task_timeout: Duration,
}

impl Default for TeamPoolConfig {
    fn default() -> Self {
        Self {
            max_concurrency: DEFAULT_TEAM_CONCURRENCY,
            max_queue: 64,
            task_timeout: Duration::from_secs(60),
        }
    }
}

impl TeamPoolConfig {
    pub fn validate(&self) -> Result<(), TeamPoolError> {
        if self.max_concurrency == 0 || self.max_concurrency > MAX_TEAM_CONCURRENCY {
            return Err(TeamPoolError::InvalidConfig);
        }
        if self.max_queue < self.max_concurrency
            || self.max_queue > MAX_TASK_RECORDS
            || self.task_timeout.is_zero()
        {
            return Err(TeamPoolError::InvalidConfig);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TeamTaskState {
    Pending,
    Runnable,
    Running,
    WaitingDependency,
    WaitingHuman,
    PendingReview,
    Completed,
    Failed,
    Canceled,
    Unknown,
}

impl TeamTaskState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Runnable => "runnable",
            Self::Running => "running",
            Self::WaitingDependency => "waiting_dependency",
            Self::WaitingHuman => "waiting_human",
            Self::PendingReview => "pending_review",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "runnable" => Some(Self::Runnable),
            "running" => Some(Self::Running),
            "waiting_dependency" => Some(Self::WaitingDependency),
            "waiting_human" => Some(Self::WaitingHuman),
            "pending_review" => Some(Self::PendingReview),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "canceled" => Some(Self::Canceled),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Canceled | Self::Unknown
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TeamPoolError {
    InvalidConfig,
    InvalidTask,
    DuplicateTask,
    UnknownTask,
    QueueFull,
    InvalidTransition,
    InvalidSnapshot,
}

impl std::fmt::Display for TeamPoolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidConfig => "invalid team pool configuration",
            Self::InvalidTask => "invalid team task specification",
            Self::DuplicateTask => "duplicate team task id",
            Self::UnknownTask => "unknown team task id",
            Self::QueueFull => "team execution queue is full",
            Self::InvalidTransition => "invalid team task state transition",
            Self::InvalidSnapshot => "invalid team pool snapshot",
        })
    }
}

impl std::error::Error for TeamPoolError {}

pub struct TeamTaskSpec {
    pub task_id: u64,
    pub member_id: u64,
    pub title: String,
    pub prompt: String,
    pub model: String,
    pub dependencies: Vec<u64>,
    pub write_lock_key: Option<String>,
    pub profile: Arc<ProviderProfile>,
    pub max_output_bytes: usize,
}

impl TeamTaskSpec {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        task_id: u64,
        member_id: u64,
        title: impl Into<String>,
        prompt: impl Into<String>,
        model: impl Into<String>,
        dependencies: Vec<u64>,
        write_lock_key: Option<String>,
        profile: Arc<ProviderProfile>,
    ) -> Self {
        Self {
            task_id,
            member_id,
            title: title.into(),
            prompt: prompt.into(),
            model: model.into(),
            dependencies,
            write_lock_key,
            profile,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
        }
    }

    fn validate(&self) -> Result<(), TeamPoolError> {
        if self.task_id == 0
            || self.member_id == 0
            || self.title.trim().is_empty()
            || self.prompt.trim().is_empty()
            || self.model.trim().is_empty()
            || self.max_output_bytes == 0
            || self.max_output_bytes > DEFAULT_MAX_OUTPUT_BYTES
            || self.prompt.len() > MAX_PROMPT_BYTES
            || self.title.len() > MAX_LABEL_BYTES
            || self.model.len() > MAX_LABEL_BYTES
            || self.dependencies.len() > MAX_TASK_RECORDS
            || self.dependencies.contains(&self.task_id)
        {
            return Err(TeamPoolError::InvalidTask);
        }
        if let Some(key) = &self.write_lock_key
            && (key.trim().is_empty() || key.len() > 256)
        {
            return Err(TeamPoolError::InvalidTask);
        }
        let mut seen = BTreeSet::new();
        for &dep in &self.dependencies {
            if dep == 0 || !seen.insert(dep) {
                return Err(TeamPoolError::InvalidTask);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TeamTaskRecord {
    pub task_id: u64,
    pub member_id: u64,
    pub title: String,
    pub model: String,
    pub dependencies: Vec<u64>,
    pub write_lock_key: Option<String>,
    pub state: TeamTaskState,
    pub output: Option<String>,
    pub usage: Option<Usage>,
    pub error: Option<String>,
    pub review_accepted: Option<bool>,
    pub started_at_ms: Option<u64>,
    pub finished_at_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TeamPoolSnapshot {
    pub paused: bool,
    pub tasks: Vec<TeamTaskRecord>,
}

impl TeamPoolSnapshot {
    pub fn to_json(&self) -> Value {
        let tasks: Vec<Value> = self
            .tasks
            .iter()
            .map(|r| {
                let usage = r.usage.as_ref().map(|u| {
                    json!({
                        "promptTokens": u.prompt_tokens,
                        "completionTokens": u.completion_tokens,
                        "totalTokens": u.total_tokens,
                    })
                });
                json!({
                    "taskId": r.task_id,
                    "memberId": r.member_id,
                    "title": r.title,
                    "model": r.model,
                    "dependencies": r.dependencies,
                    "writeLockKey": r.write_lock_key,
                    "state": r.state.as_str(),
                    "output": r.output,
                    "usage": usage,
                    "error": r.error,
                    "reviewAccepted": r.review_accepted,
                    "startedAtMs": r.started_at_ms,
                    "finishedAtMs": r.finished_at_ms,
                })
            })
            .collect();
        json!({
            "schema": 1,
            "paused": self.paused,
            "tasks": tasks,
        })
    }

    pub fn from_json(value: &Value) -> Result<Self, TeamPoolError> {
        let obj = value.as_object().ok_or(TeamPoolError::InvalidSnapshot)?;
        if obj.get("schema").and_then(Value::as_u64) != Some(1) {
            return Err(TeamPoolError::InvalidSnapshot);
        }
        let paused = obj
            .get("paused")
            .and_then(Value::as_bool)
            .ok_or(TeamPoolError::InvalidSnapshot)?;
        let raw_tasks = obj
            .get("tasks")
            .and_then(Value::as_array)
            .ok_or(TeamPoolError::InvalidSnapshot)?;
        if raw_tasks.len() > MAX_TASK_RECORDS {
            return Err(TeamPoolError::InvalidSnapshot);
        }
        let mut seen = BTreeSet::new();
        let mut tasks = Vec::with_capacity(raw_tasks.len());
        for entry in raw_tasks {
            let task = parse_record(entry.as_object().ok_or(TeamPoolError::InvalidSnapshot)?)?;
            if !seen.insert(task.task_id) {
                return Err(TeamPoolError::InvalidSnapshot);
            }
            tasks.push(task);
        }
        let snapshot = Self { paused, tasks };
        snapshot.validate()?;
        Ok(snapshot)
    }

    fn validate(&self) -> Result<(), TeamPoolError> {
        if self.tasks.len() > MAX_TASK_RECORDS {
            return Err(TeamPoolError::InvalidSnapshot);
        }
        let mut ids = BTreeSet::new();
        for task in &self.tasks {
            let mut deps = BTreeSet::new();
            if task.task_id == 0
                || task.member_id == 0
                || !ids.insert(task.task_id)
                || task.title.trim().is_empty()
                || task.title.len() > MAX_LABEL_BYTES
                || task.model.trim().is_empty()
                || task.model.len() > MAX_LABEL_BYTES
                || task.dependencies.len() > MAX_TASK_RECORDS
                || task
                    .dependencies
                    .iter()
                    .any(|&dep| dep == 0 || dep == task.task_id || !deps.insert(dep))
                || task
                    .write_lock_key
                    .as_ref()
                    .is_some_and(|key| key.trim().is_empty() || key.len() > 256)
                || task
                    .error
                    .as_ref()
                    .is_some_and(|error| error.len() > MAX_LABEL_BYTES)
                || task.output.as_ref().is_some_and(|output| {
                    output.trim().is_empty()
                        || output.len() > DEFAULT_MAX_OUTPUT_BYTES
                        || output.contains('\0')
                })
                || matches!(
                    task.state,
                    TeamTaskState::Completed | TeamTaskState::PendingReview
                ) != task.output.is_some()
                || (task.state == TeamTaskState::Completed) != (task.review_accepted == Some(true))
                || (task.review_accepted == Some(false) && task.state != TeamTaskState::Failed)
            {
                return Err(TeamPoolError::InvalidSnapshot);
            }
        }
        Ok(())
    }
}

fn parse_record(obj: &Map<String, Value>) -> Result<TeamTaskRecord, TeamPoolError> {
    let task_id = obj
        .get("taskId")
        .and_then(Value::as_u64)
        .filter(|&v| v > 0)
        .ok_or(TeamPoolError::InvalidSnapshot)?;
    let member_id = obj
        .get("memberId")
        .and_then(Value::as_u64)
        .filter(|&v| v > 0)
        .ok_or(TeamPoolError::InvalidSnapshot)?;
    let title = obj
        .get("title")
        .and_then(Value::as_str)
        .ok_or(TeamPoolError::InvalidSnapshot)?
        .to_owned();
    let model = obj
        .get("model")
        .and_then(Value::as_str)
        .ok_or(TeamPoolError::InvalidSnapshot)?
        .to_owned();
    let deps_raw = obj
        .get("dependencies")
        .and_then(Value::as_array)
        .ok_or(TeamPoolError::InvalidSnapshot)?;
    let mut dependencies = Vec::with_capacity(deps_raw.len());
    for d in deps_raw {
        dependencies.push(
            d.as_u64()
                .filter(|&v| v > 0)
                .ok_or(TeamPoolError::InvalidSnapshot)?,
        );
    }
    let write_lock_key = match obj.get("writeLockKey") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return Err(TeamPoolError::InvalidSnapshot),
    };
    let state = obj
        .get("state")
        .and_then(Value::as_str)
        .and_then(TeamTaskState::parse)
        .ok_or(TeamPoolError::InvalidSnapshot)?;
    let output = opt_string(obj, "output")?;
    let error = opt_string(obj, "error")?;
    let usage = match obj.get("usage") {
        None | Some(Value::Null) => None,
        Some(Value::Object(u)) => Some(Usage {
            prompt_tokens: u
                .get("promptTokens")
                .and_then(Value::as_u64)
                .ok_or(TeamPoolError::InvalidSnapshot)?,
            completion_tokens: u
                .get("completionTokens")
                .and_then(Value::as_u64)
                .ok_or(TeamPoolError::InvalidSnapshot)?,
            total_tokens: u
                .get("totalTokens")
                .and_then(Value::as_u64)
                .ok_or(TeamPoolError::InvalidSnapshot)?,
        }),
        Some(_) => return Err(TeamPoolError::InvalidSnapshot),
    };
    let review_accepted = match obj.get("reviewAccepted") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(TeamPoolError::InvalidSnapshot),
    };
    let started_at_ms = opt_u64(obj, "startedAtMs")?;
    let finished_at_ms = opt_u64(obj, "finishedAtMs")?;
    Ok(TeamTaskRecord {
        task_id,
        member_id,
        title,
        model,
        dependencies,
        write_lock_key,
        state,
        output,
        usage,
        error,
        review_accepted,
        started_at_ms,
        finished_at_ms,
    })
}

fn opt_string(obj: &Map<String, Value>, key: &str) -> Result<Option<String>, TeamPoolError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(TeamPoolError::InvalidSnapshot),
    }
}

fn opt_u64(obj: &Map<String, Value>, key: &str) -> Result<Option<u64>, TeamPoolError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n.as_u64().map(Some).ok_or(TeamPoolError::InvalidSnapshot),
        Some(_) => Err(TeamPoolError::InvalidSnapshot),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TeamSummaryReport {
    pub completed_tasks: Vec<TeamTaskRecord>,
    pub summary_text: String,
}

struct TaskEntry {
    record: TeamTaskRecord,
    prompt: Option<String>,
    profile: Option<Arc<ProviderProfile>>,
    max_output_bytes: usize,
}

struct PoolState {
    paused: bool,
    recovered_read_only: bool,
    tasks: BTreeMap<u64, TaskEntry>,
    fifo_queue: VecDeque<u64>,
    active_locks: BTreeSet<String>,
    active_cancels: BTreeMap<u64, Cancellation>,
}

struct Inner {
    config: TeamPoolConfig,
    transport: Arc<Transport>,
    semaphore: Arc<Semaphore>,
    state: Mutex<PoolState>,
    notify: tokio::sync::Notify,
}

#[derive(Clone)]
pub struct TeamExecutionPool {
    inner: Arc<Inner>,
}

impl TeamExecutionPool {
    pub fn new(config: TeamPoolConfig, transport: Transport) -> Result<Self, TeamPoolError> {
        config.validate()?;
        Ok(Self {
            inner: Arc::new(Inner {
                semaphore: Arc::new(Semaphore::new(config.max_concurrency)),
                config,
                transport: Arc::new(transport),
                state: Mutex::new(PoolState {
                    paused: false,
                    recovered_read_only: false,
                    tasks: BTreeMap::new(),
                    fifo_queue: VecDeque::new(),
                    active_locks: BTreeSet::new(),
                    active_cancels: BTreeMap::new(),
                }),
                notify: tokio::sync::Notify::new(),
            }),
        })
    }

    /// Restores display-only, untrusted snapshot records. The returned pool
    /// cannot submit, review or cancel tasks. Snapshot JSON cannot establish
    /// accepted dependency evidence for an actual provider request.
    pub fn restore_snapshot(
        config: TeamPoolConfig,
        transport: Transport,
        snapshot: TeamPoolSnapshot,
    ) -> Result<Self, TeamPoolError> {
        snapshot.validate()?;
        let pool = Self::new(config, transport)?;
        let mut state = pool
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.paused = snapshot.paused;
        state.recovered_read_only = true;
        for mut record in snapshot.tasks {
            if !record.state.is_terminal() {
                record.state = TeamTaskState::Unknown;
                record.error = Some("outcome unknown after restart; not replayed".to_owned());
                record.finished_at_ms = record.finished_at_ms.or_else(|| Some(now_ms()));
                record.output = None;
                record.usage = None;
                record.review_accepted = None;
            }
            state.tasks.insert(
                record.task_id,
                TaskEntry {
                    record,
                    prompt: None,
                    profile: None,
                    max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
                },
            );
        }
        drop(state);
        Ok(pool)
    }

    pub fn submit(&self, spec: TeamTaskSpec) -> Result<TeamTaskState, TeamPoolError> {
        spec.validate()?;
        let initial_state = {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.recovered_read_only {
                return Err(TeamPoolError::InvalidTransition);
            }
            if state.tasks.contains_key(&spec.task_id) {
                return Err(TeamPoolError::DuplicateTask);
            }
            // Waiting dependencies and pending review also consume bounded
            // outstanding capacity; neither may bypass the queue limit.
            if state.tasks.len() >= MAX_TASK_RECORDS
                || state
                    .tasks
                    .values()
                    .filter(|task| !task.record.state.is_terminal())
                    .count()
                    >= self.inner.config.max_queue
            {
                return Err(TeamPoolError::QueueFull);
            }
            let deps_satisfied = dependencies_completed(&state.tasks, &spec.dependencies);
            let task_state = if deps_satisfied {
                TeamTaskState::Runnable
            } else {
                TeamTaskState::WaitingDependency
            };
            let task_id = spec.task_id;
            let entry = TaskEntry {
                record: TeamTaskRecord {
                    task_id,
                    member_id: spec.member_id,
                    title: spec.title,
                    model: spec.model,
                    dependencies: spec.dependencies,
                    write_lock_key: spec.write_lock_key,
                    state: task_state,
                    output: None,
                    usage: None,
                    error: None,
                    review_accepted: None,
                    started_at_ms: None,
                    finished_at_ms: None,
                },
                prompt: Some(spec.prompt),
                profile: Some(spec.profile),
                max_output_bytes: spec.max_output_bytes,
            };
            state.tasks.insert(task_id, entry);
            if task_state == TeamTaskState::Runnable {
                state.fifo_queue.push_back(task_id);
            }
            task_state
        };
        self.pump();
        self.inner.notify.notify_waiters();
        Ok(initial_state)
    }

    pub fn pause(&self) {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.paused = true;
    }

    pub fn resume(&self) {
        {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.paused = false;
        }
        self.pump();
    }

    pub fn cancel_task(&self, task_id: u64) -> Result<(), TeamPoolError> {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.recovered_read_only {
            return Err(TeamPoolError::InvalidTransition);
        }
        let phase = state
            .tasks
            .get(&task_id)
            .ok_or(TeamPoolError::UnknownTask)?
            .record
            .state;
        if phase.is_terminal() {
            return Err(TeamPoolError::InvalidTransition);
        }
        if phase == TeamTaskState::Running {
            let cancel = state
                .active_cancels
                .get(&task_id)
                .ok_or(TeamPoolError::InvalidTransition)?;
            if cancel.is_cancelled() {
                return Err(TeamPoolError::InvalidTransition);
            }
            // Hold the state lock until the latch is set, so a late result
            // cannot win a cancellation that was already accepted.
            cancel.cancel();
            return Ok(());
        }
        let entry = state
            .tasks
            .get_mut(&task_id)
            .ok_or(TeamPoolError::UnknownTask)?;
        if phase == TeamTaskState::PendingReview {
            // A completed provider response is not a pre-dispatch cancel.
            return Err(TeamPoolError::InvalidTransition);
        }
        entry.record.state = TeamTaskState::Canceled;
        entry.record.finished_at_ms = Some(now_ms());
        entry.record.error = Some("canceled before dispatch".to_owned());
        entry.prompt = None;
        entry.profile = None;
        state.fifo_queue.retain(|&id| id != task_id);
        drop(state);
        self.inner.notify.notify_waiters();
        Ok(())
    }

    /// Explicit human review gate. Only `accept == true` transitions a task to
    /// `Completed` and unlocks waiting downstream dependents.
    pub fn review_task(&self, task_id: u64, accept: bool) -> Result<TeamTaskState, TeamPoolError> {
        let next_state = {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.recovered_read_only {
                return Err(TeamPoolError::InvalidTransition);
            }
            let entry = state
                .tasks
                .get_mut(&task_id)
                .ok_or(TeamPoolError::UnknownTask)?;
            if entry.record.state != TeamTaskState::PendingReview {
                return Err(TeamPoolError::InvalidTransition);
            }
            if accept {
                entry.record.state = TeamTaskState::Completed;
                entry.record.review_accepted = Some(true);
            } else {
                entry.record.state = TeamTaskState::Failed;
                entry.record.review_accepted = Some(false);
                entry.record.output = None;
                entry.record.error = Some("rejected during review".to_owned());
            }
            let resulting = entry.record.state;
            if accept {
                let mut newly_ready = Vec::new();
                for (&id, candidate) in &state.tasks {
                    if candidate.record.state == TeamTaskState::WaitingDependency
                        && candidate.prompt.is_some()
                        && candidate.profile.is_some()
                        && dependencies_completed(&state.tasks, &candidate.record.dependencies)
                    {
                        newly_ready.push(id);
                    }
                }
                for id in newly_ready {
                    if let Some(candidate) = state.tasks.get_mut(&id) {
                        candidate.record.state = TeamTaskState::Runnable;
                        if !state.fifo_queue.contains(&id) {
                            state.fifo_queue.push_back(id);
                        }
                    }
                }
            }
            resulting
        };
        self.pump();
        self.inner.notify.notify_waiters();
        Ok(next_state)
    }

    pub fn record(&self, task_id: u64) -> Option<TeamTaskRecord> {
        let state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.tasks.get(&task_id).map(|e| e.record.clone())
    }

    pub fn records(&self) -> Vec<TeamTaskRecord> {
        let state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.tasks.values().map(|e| e.record.clone()).collect()
    }

    pub fn snapshot(&self) -> TeamPoolSnapshot {
        let state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        TeamPoolSnapshot {
            paused: state.paused,
            tasks: state.tasks.values().map(|e| e.record.clone()).collect(),
        }
    }

    pub fn aggregate_completed_results(&self) -> TeamSummaryReport {
        use std::fmt::Write as _;
        let state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.recovered_read_only {
            return TeamSummaryReport {
                completed_tasks: Vec::new(),
                summary_text: String::new(),
            };
        }
        let completed_tasks: Vec<TeamTaskRecord> = state
            .tasks
            .values()
            .filter(|e| {
                e.record.state == TeamTaskState::Completed && e.record.review_accepted == Some(true)
            })
            .map(|e| e.record.clone())
            .collect();
        let mut summary_text = String::new();
        for task in &completed_tasks {
            let output = task.output.as_deref().unwrap_or("");
            let _ = writeln!(
                summary_text,
                "## Task {} (member {}, model {}): {}\n{}\n",
                task.task_id, task.member_id, task.model, task.title, output
            );
        }
        TeamSummaryReport {
            completed_tasks,
            summary_text,
        }
    }

    pub async fn wait_for_state(
        &self,
        task_id: u64,
        predicate: impl Fn(TeamTaskState) -> bool,
        timeout: Duration,
    ) -> Result<TeamTaskRecord, TeamPoolError> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let notified = self.inner.notify.notified();
            if let Some(rec) = self.record(task_id)
                && predicate(rec.state)
            {
                return Ok(rec);
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(TeamPoolError::InvalidTransition);
            }
            let _ = tokio::time::timeout_at(deadline, notified).await;
        }
    }

    fn pump(&self) {
        let mut launches = Vec::new();
        {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.paused || state.recovered_read_only {
                return;
            }
            let mut deferred = VecDeque::new();
            while let Some(task_id) = state.fifo_queue.pop_front() {
                let can_run = {
                    let Some(entry) = state.tasks.get(&task_id) else {
                        continue;
                    };
                    if entry.record.state != TeamTaskState::Runnable
                        || entry.prompt.is_none()
                        || entry.profile.is_none()
                    {
                        continue;
                    }
                    if let Some(lock_key) = &entry.record.write_lock_key
                        && state.active_locks.contains(lock_key)
                    {
                        false
                    } else {
                        true
                    }
                };
                if !can_run {
                    deferred.push_back(task_id);
                    continue;
                }
                let Ok(permit) = self.inner.semaphore.clone().try_acquire_owned() else {
                    deferred.push_back(task_id);
                    // Semaphore saturated; keep remaining queue items in FIFO order.
                    while let Some(rest) = state.fifo_queue.pop_front() {
                        deferred.push_back(rest);
                    }
                    break;
                };
                let entry = state.tasks.get_mut(&task_id).expect("checked task exists");
                let prompt = entry.prompt.take().expect("checked prompt");
                let profile = entry.profile.take().expect("checked profile");
                let model = entry.record.model.clone();
                let write_lock_key = entry.record.write_lock_key.clone();
                let max_output_bytes = entry.max_output_bytes;
                let cancel = Cancellation::new();
                entry.record.state = TeamTaskState::Running;
                entry.record.started_at_ms = Some(now_ms());
                if let Some(lock_key) = &write_lock_key {
                    state.active_locks.insert(lock_key.clone());
                }
                state.active_cancels.insert(task_id, cancel.clone());
                launches.push((
                    task_id,
                    prompt,
                    model,
                    profile,
                    write_lock_key,
                    max_output_bytes,
                    cancel,
                    permit,
                ));
            }
            state.fifo_queue = deferred;
        }

        for (task_id, prompt, model, profile, write_lock_key, max_output_bytes, cancel, permit) in
            launches
        {
            let pool = self.clone();
            let transport = self.inner.transport.clone();
            let timeout = self.inner.config.task_timeout;
            tokio::spawn(async move {
                let outcome = run_single_task(
                    &transport,
                    &profile,
                    &model,
                    &prompt,
                    max_output_bytes,
                    &cancel,
                    timeout,
                )
                .await;
                {
                    let mut state = pool
                        .inner
                        .state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if let Some(lock_key) = &write_lock_key {
                        state.active_locks.remove(lock_key);
                    }
                    state.active_cancels.remove(&task_id);
                    if let Some(entry) = state.tasks.get_mut(&task_id)
                        && entry.record.state == TeamTaskState::Running
                    {
                        entry.record.finished_at_ms = Some(now_ms());
                        // A running cancellation is terminal only once the
                        // owning transport future has actually returned.
                        let outcome = if cancel.is_cancelled() {
                            TaskOutcome::Unknown("remote outcome unknown after cancel".to_owned())
                        } else {
                            outcome
                        };
                        match outcome {
                            TaskOutcome::PendingReview { output, usage } => {
                                entry.record.state = TeamTaskState::PendingReview;
                                entry.record.output = Some(output);
                                entry.record.usage = usage;
                            }
                            TaskOutcome::Unknown(reason) => {
                                entry.record.state = TeamTaskState::Unknown;
                                entry.record.error = Some(reason);
                            }
                            TaskOutcome::Failed(reason) => {
                                entry.record.state = TeamTaskState::Failed;
                                entry.record.error = Some(reason);
                            }
                        }
                    }
                }
                drop(permit);
                pool.pump();
                pool.inner.notify.notify_waiters();
            });
        }
    }
}

enum TaskOutcome {
    PendingReview {
        output: String,
        usage: Option<Usage>,
    },
    Unknown(String),
    Failed(String),
}

async fn run_single_task(
    transport: &Transport,
    profile: &ProviderProfile,
    model: &str,
    prompt: &str,
    max_output_bytes: usize,
    cancel: &Cancellation,
    timeout: Duration,
) -> TaskOutcome {
    if cancel.is_cancelled() {
        return TaskOutcome::Unknown("launch cancelled; remote outcome unknown".to_owned());
    }
    let request = json!({
        "model": model,
        "stream": true,
        "n": 1,
        "messages": [{ "role": "user", "content": prompt }],
    });
    let mut output = String::new();
    let mut usage: Option<Usage> = None;
    let mut finished = false;
    let mut stream_err: Option<&'static str> = None;

    let fut = profile.stream(transport, &request, cancel, |event| {
        if stream_err.is_some() {
            return;
        }
        match event {
            Event::Delta(delta) => {
                if delta.index != 0
                    || finished
                    || delta
                        .role
                        .as_deref()
                        .is_some_and(|role| role != "assistant")
                {
                    stream_err = Some("unexpected choice or role");
                    return;
                }
                if delta.refusal {
                    stream_err = Some("provider refused request");
                    return;
                }
                if !delta.tools.is_empty() {
                    stream_err = Some("unexpected tool call in team task");
                    return;
                }
                if let Some(chunk) = delta.content {
                    if chunk.contains('\0')
                        || output.len().saturating_add(chunk.len()) > max_output_bytes
                    {
                        stream_err = Some("output exceeded limit");
                        return;
                    }
                    output.push_str(&chunk);
                }
            }
            Event::Finish { index, reason } => match reason {
                FinishReason::Stop if index == 0 && !finished => {
                    finished = true;
                }
                FinishReason::Stop | FinishReason::Length => {
                    stream_err = Some("invalid or truncated finish");
                }
                FinishReason::ContentFilter => {
                    stream_err = Some("provider content filter");
                }
                FinishReason::ToolCalls | FinishReason::FunctionCall => {
                    stream_err = Some("unexpected tool call finish");
                }
                FinishReason::Other => {
                    stream_err = Some("unsupported finish reason");
                }
            },
            Event::Usage(u) => {
                usage = Some(u);
            }
            Event::Done => {}
        }
    });

    match tokio::time::timeout(timeout, fut).await {
        Err(_) => {
            cancel.cancel();
            TaskOutcome::Unknown("task timed out; remote outcome unknown".to_owned())
        }
        Ok(Err(ProfileError::Transport(failure))) => {
            if cancel.is_cancelled() || failure.delivery == Delivery::MayHaveReachedProvider {
                TaskOutcome::Unknown(format!("{:?}; remote outcome unknown", failure.kind))
            } else {
                TaskOutcome::Failed(format!("{:?}", failure.kind))
            }
        }
        Ok(Err(ProfileError::Credential(err))) => TaskOutcome::Failed(format!("credential: {err}")),
        Ok(Ok(())) => {
            if cancel.is_cancelled() {
                TaskOutcome::Unknown("remote outcome unknown after cancel".to_owned())
            } else if let Some(err) = stream_err {
                TaskOutcome::Failed(err.to_owned())
            } else if !finished || output.trim().is_empty() {
                TaskOutcome::Failed("incomplete or empty assistant result".to_owned())
            } else {
                TaskOutcome::PendingReview { output, usage }
            }
        }
    }
}

fn dependencies_completed(tasks: &BTreeMap<u64, TaskEntry>, deps: &[u64]) -> bool {
    deps.iter().all(|dep| {
        tasks.get(dep).is_some_and(|entry| {
            entry.record.state == TeamTaskState::Completed
                && entry.record.review_accepted == Some(true)
        })
    })
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
