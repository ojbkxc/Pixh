//! Private fixture-only v6 journal records and replay. No provider, OS tools,
//! real project files, native consent, renderer IPC, or production capability.
//! The sole CatalogStore owns all records and typed bodies.
use super::*;
use pixh_core::DispatchFence;
use pixh_tool_broker::{
    Field, FixtureMetadata,
    durable::{
        self, Admission, Context, End, ExecutionIdentity, FixtureIdentity, Ledger, OutputRef,
        ProjectFact, Settlement,
    },
};

pub(super) const FIXTURE_NAME: &str = "private-tool-fixture";
pub(super) const FIXTURE_SUMMARY: &str = "真实本地 fixture";
pub(super) fn metadata() -> Result<FixtureMetadata, StoreError> {
    FixtureMetadata::new(FIXTURE_NAME.into(), FIXTURE_SUMMARY.into(), 17)
        .map_err(|_| StoreError::CorruptState)
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Binding {
    pub identity: FixtureIdentity,
    pub grant: Option<ProjectFact>,
    pub ledger: Ledger,
    pub settlement_requests: BTreeMap<String, RequestId>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Write {
    Arm {
        key: RunKey,
        workspace_revision: u64,
        fixture_sha256: [u8; 32],
    },
    Started {
        identity: FixtureIdentity,
        workspace_revision: u64,
    },
    Admit(Admission),
    Settle {
        settlement: Settlement,
        body: Option<Vec<u8>>,
    },
    Close {
        identity: FixtureIdentity,
        workspace_revision: u64,
    },
}
impl Write {
    pub(super) fn body_bytes(&self) -> Option<&[u8]> {
        if let Self::Settle { body, .. } = self {
            body.as_deref()
        } else {
            None
        }
    }
    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::Arm {
                key,
                workspace_revision,
                fixture_sha256,
            } => {
                out.push(18);
                put_key(out, *key);
                put_u64(out, *workspace_revision);
                out.extend_from_slice(fixture_sha256);
            }
            Self::Started {
                identity,
                workspace_revision,
            } => {
                out.push(19);
                put_identity(out, *identity);
                put_u64(out, *workspace_revision);
            }
            Self::Admit(a) => {
                out.push(20);
                put_u64(out, a.expected_revision);
                put_execution(out, a.identity);
                put_u64(out, a.grant.grant_id);
                put_u64(out, a.grant.revision);
                out.extend_from_slice(&a.grant.scope_sha256);
                put_call(out, &a.call_id);
                out.push(match a.field {
                    Field::Name => 1,
                    Field::Summary => 2,
                    Field::RecordCount => 3,
                });
                out.extend_from_slice(&a.request_sha256);
                out.extend_from_slice(&a.review_sha256);
            }
            Self::Settle { settlement: s, .. } => {
                out.push(21);
                put_u64(out, s.expected_revision);
                put_execution(out, s.identity);
                put_call(out, &s.call_id);
                out.extend_from_slice(&s.admission_sha256);
                match s.end {
                    End::Completed(r) => {
                        out.push(1);
                        out.extend_from_slice(&r.bytes.to_le_bytes());
                        out.extend_from_slice(&r.sha256);
                    }
                    End::NotAttempted => out.push(2),
                    End::Unknown => out.push(3),
                }
            }
            Self::Close {
                identity,
                workspace_revision,
            } => {
                out.push(22);
                put_identity(out, *identity);
                put_u64(out, *workspace_revision);
            }
        }
    }
    pub(super) fn decode(
        raw: &[u8],
        conn: &Connection,
        request: RequestId,
    ) -> Result<Self, StoreError> {
        let mut c = Cursor(raw);
        let tag = c.byte()?;
        let result = match tag {
            18 => Self::Arm {
                key: c.key()?,
                workspace_revision: c.u64()?,
                fixture_sha256: c.array()?,
            },
            19 => Self::Started {
                identity: c.identity()?,
                workspace_revision: c.u64()?,
            },
            20 => {
                let expected_revision = c.u64()?;
                let identity = ExecutionIdentity::Fixture(c.identity()?);
                let grant = ProjectFact {
                    grant_id: c.u64()?,
                    revision: c.u64()?,
                    scope_sha256: c.array()?,
                };
                let call_id = c.call()?;
                let field = match c.byte()? {
                    1 => Field::Name,
                    2 => Field::Summary,
                    3 => Field::RecordCount,
                    _ => return Err(StoreError::CorruptState),
                };
                Self::Admit(Admission {
                    expected_revision,
                    identity,
                    grant,
                    call_id,
                    field,
                    request_sha256: c.array()?,
                    review_sha256: c.array()?,
                })
            }
            21 => {
                let expected_revision = c.u64()?;
                let identity = ExecutionIdentity::Fixture(c.identity()?);
                let call_id = c.call()?;
                let admission_sha256 = c.array()?;
                let (end, body) = match c.byte()? {
                    1 => {
                        let bytes = u16::from_le_bytes(c.array()?);
                        if bytes == 0 || usize::from(bytes) > pixh_tool_broker::MAX_OUTPUT_BYTES {
                            return Err(StoreError::CorruptState);
                        }
                        let sha256 = c.array()?;
                        let body = transcript::read_body(conn, request, u64::from(bytes))?;
                        (End::Completed(OutputRef { bytes, sha256 }), Some(body))
                    }
                    2 => (End::NotAttempted, None),
                    3 => (End::Unknown, None),
                    _ => return Err(StoreError::CorruptState),
                };
                Self::Settle {
                    settlement: Settlement {
                        expected_revision,
                        identity,
                        call_id,
                        admission_sha256,
                        end,
                    },
                    body,
                }
            }
            22 => Self::Close {
                identity: c.identity()?,
                workspace_revision: c.u64()?,
            },
            _ => return Err(StoreError::CorruptState),
        };
        if !c.0.is_empty() {
            return Err(StoreError::CorruptState);
        }
        Ok(result)
    }
}
fn put_u64(out: &mut Vec<u8>, n: u64) {
    out.extend_from_slice(&n.to_le_bytes());
}
fn put_key(out: &mut Vec<u8>, k: RunKey) {
    for n in [k.workspace.get(), k.epoch.get(), k.run.get()] {
        put_u64(out, n);
    }
}
fn put_identity(out: &mut Vec<u8>, i: FixtureIdentity) {
    put_key(out, i.key);
    put_u64(out, i.fence.get());
    out.extend_from_slice(&i.fixture_sha256);
}
// Invalid alternative identity is encoded with an impossible empty digest,
// then rejected by proposal before commit. No model identity can enter v6.
fn put_execution(out: &mut Vec<u8>, i: ExecutionIdentity) {
    match i {
        ExecutionIdentity::Fixture(i) => put_identity(out, i),
        ExecutionIdentity::Model(m) => put_identity(
            out,
            FixtureIdentity {
                key: m.key,
                fence: m.fence,
                fixture_sha256: [0; 32],
            },
        ),
    }
}
fn put_call(out: &mut Vec<u8>, id: &str) {
    out.push(id.len().try_into().unwrap_or(0));
    out.extend_from_slice(id.as_bytes());
}
struct Cursor<'a>(&'a [u8]);
impl Cursor<'_> {
    fn array<const N: usize>(&mut self) -> Result<[u8; N], StoreError> {
        let value = self
            .0
            .get(..N)
            .ok_or(StoreError::CorruptState)?
            .try_into()
            .map_err(|_| StoreError::CorruptState)?;
        self.0 = &self.0[N..];
        Ok(value)
    }
    fn byte(&mut self) -> Result<u8, StoreError> {
        Ok(self.array::<1>()?[0])
    }
    fn u64(&mut self) -> Result<u64, StoreError> {
        Ok(u64::from_le_bytes(self.array()?))
    }
    fn key(&mut self) -> Result<RunKey, StoreError> {
        Ok(RunKey {
            workspace: WorkspaceId::new(self.u64()?).ok_or(StoreError::CorruptState)?,
            epoch: WorkspaceEpoch::new(self.u64()?).ok_or(StoreError::CorruptState)?,
            run: RunId::new(self.u64()?).ok_or(StoreError::CorruptState)?,
        })
    }
    fn identity(&mut self) -> Result<FixtureIdentity, StoreError> {
        Ok(FixtureIdentity {
            key: self.key()?,
            fence: DispatchFence::from_persisted(self.u64()?).ok_or(StoreError::CorruptState)?,
            fixture_sha256: self.array()?,
        })
    }
    fn call(&mut self) -> Result<String, StoreError> {
        let len = usize::from(self.byte()?);
        if !(1..=64).contains(&len) {
            return Err(StoreError::CorruptState);
        }
        let value = self.0.get(..len).ok_or(StoreError::CorruptState)?;
        self.0 = &self.0[len..];
        if !value
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(StoreError::CorruptState);
        }
        String::from_utf8(value.to_vec()).map_err(|_| StoreError::CorruptState)
    }
}
fn fixture(i: ExecutionIdentity) -> Result<FixtureIdentity, StoreError> {
    match i {
        ExecutionIdentity::Fixture(f) => Ok(f),
        _ => Err(StoreError::InvalidInput),
    }
}
fn grant(request: RequestId, revision: u64, i: FixtureIdentity) -> ProjectFact {
    let mut h = Sha256::new();
    h.update(b"PIXH/private-fixture-grant/v1\0");
    for n in [
        request.get(),
        revision,
        i.key.workspace.get(),
        i.key.epoch.get(),
        i.key.run.get(),
        i.fence.get(),
    ] {
        h.update(n.to_le_bytes());
    }
    h.update(i.fixture_sha256);
    ProjectFact {
        grant_id: request.get(),
        revision,
        scope_sha256: h.finalize().into(),
    }
}
pub(super) fn binding(state: &Catalog, key: RunKey) -> Result<(&Desk, &Binding), StoreError> {
    let d = state
        .desks
        .get(&key.workspace)
        .ok_or(StoreError::WorkspaceNotFound)?;
    let b = d
        .tool_fixtures
        .get(&key.run)
        .ok_or(StoreError::InvalidInput)?;
    if b.identity.key != key {
        return Err(StoreError::InvalidInput);
    }
    Ok((d, b))
}
pub(super) fn context(state: &Catalog, i: FixtureIdentity) -> Result<Context, StoreError> {
    if state.selected != Some(i.key.workspace) {
        return Err(StoreError::InvalidInput);
    }
    let (d, b) = binding(state, i.key)?;
    if b.identity != i {
        return Err(StoreError::RequestConflict);
    }
    Ok(Context {
        revision: state.revision,
        run: *d.workspace.get(i.key)?,
        identity: ExecutionIdentity::Fixture(i),
        grant: b.grant,
    })
}
pub(super) fn arm_record(
    state: &Catalog,
    workspace: WorkspaceId,
    epoch: WorkspaceEpoch,
) -> Result<Write, StoreError> {
    if state.selected != Some(workspace) {
        return Err(StoreError::InvalidInput);
    }
    // Private rehearsal permits only one live core run anywhere; no overlap
    // with team/model/other fixture ownership, nor resuming old admissions.
    if state
        .desks
        .values()
        .any(|d| d.workspace.list().any(|r| r.phase != RunPhase::Closed))
    {
        return Err(StoreError::Unavailable);
    }
    let Record::Core {
        workspace_revision,
        command: Command::Queue(key),
    } = state.local_queue(workspace, epoch)?
    else {
        return Err(StoreError::CorruptState);
    };
    Ok(Write::Arm {
        key,
        workspace_revision,
        fixture_sha256: metadata()?.digest(),
    })
}
pub(super) fn apply(
    state: &mut Catalog,
    request: RequestId,
    w: &Write,
) -> Result<Option<Intent>, StoreError> {
    match w {
        Write::Arm {
            key,
            workspace_revision,
            fixture_sha256,
        } => {
            if arm_record(state, key.workspace, key.epoch)? != *w {
                return Err(StoreError::RequestConflict);
            }
            if state.apply_core(*workspace_revision, Command::Queue(*key))? != (true, None) {
                return Err(StoreError::CorruptState);
            }
            let rev = state
                .desks
                .get(&key.workspace)
                .ok_or(StoreError::CorruptState)?
                .workspace
                .revision();
            let (changed, intent) = state.apply_core(rev, Command::ArmDispatch(*key))?;
            let Some(Intent::Launch {
                key: launched,
                fence,
            }) = intent
            else {
                return Err(StoreError::CorruptState);
            };
            if !changed || launched != *key {
                return Err(StoreError::CorruptState);
            }
            let b = Binding {
                identity: FixtureIdentity {
                    key: *key,
                    fence,
                    fixture_sha256: *fixture_sha256,
                },
                grant: None,
                ledger: Ledger::default(),
                settlement_requests: BTreeMap::new(),
            };
            let d = state
                .desks
                .get_mut(&key.workspace)
                .ok_or(StoreError::CorruptState)?;
            if d.tool_fixtures.insert(key.run, b).is_some() {
                return Err(StoreError::CorruptState);
            }
            Ok(intent)
        }
        Write::Started {
            identity,
            workspace_revision,
        } => {
            let c = context(state, *identity)?;
            if c.grant.is_some()
                || c.run.phase != RunPhase::DispatchUncertain
                || c.run.cancel_requested
            {
                return Err(StoreError::InvalidInput);
            }
            if state.apply_core(
                *workspace_revision,
                Command::ConfirmStarted {
                    key: identity.key,
                    fence: identity.fence,
                },
            )? != (true, None)
            {
                return Err(StoreError::CorruptState);
            }
            let revision = state.revision.checked_add(1).ok_or(StoreError::Bound)?;
            let b = state
                .desks
                .get_mut(&identity.key.workspace)
                .and_then(|d| d.tool_fixtures.get_mut(&identity.key.run))
                .ok_or(StoreError::CorruptState)?;
            b.grant = Some(grant(request, revision, *identity));
            Ok(None)
        }
        Write::Admit(a) => {
            let i = fixture(a.identity)?;
            let c = context(state, i)?;
            let (_, b) = binding(state, i.key)?;
            let next = b
                .ledger
                .propose(c, &durable::Record::Admit(a.clone()), None)
                .map_err(|_| StoreError::InvalidInput)?;
            state
                .desks
                .get_mut(&i.key.workspace)
                .and_then(|d| d.tool_fixtures.get_mut(&i.key.run))
                .ok_or(StoreError::CorruptState)?
                .ledger = next;
            Ok(None)
        }
        Write::Settle {
            settlement: s,
            body,
        } => {
            let i = fixture(s.identity)?;
            let c = context(state, i)?;
            let (_, b) = binding(state, i.key)?;
            let next = b
                .ledger
                .propose(c, &durable::Record::Settle(s.clone()), body.as_deref())
                .map_err(|_| StoreError::InvalidInput)?;
            let b = state
                .desks
                .get_mut(&i.key.workspace)
                .and_then(|d| d.tool_fixtures.get_mut(&i.key.run))
                .ok_or(StoreError::CorruptState)?;
            b.ledger = next;
            if b.settlement_requests
                .insert(s.call_id.clone(), request)
                .is_some()
            {
                return Err(StoreError::CorruptState);
            }
            Ok(None)
        }
        Write::Close {
            identity,
            workspace_revision,
        } => {
            let c = context(state, *identity)?;
            let (_, b) = binding(state, identity.key)?;
            if b.ledger.unresolved().is_some()
                || !matches!(
                    c.run.phase,
                    RunPhase::Running | RunPhase::Stopping | RunPhase::DispatchUncertain
                )
            {
                return Err(StoreError::InvalidInput);
            }
            if state.apply_core(
                *workspace_revision,
                Command::ConfirmExit {
                    key: identity.key,
                    fence: identity.fence,
                },
            )? != (true, None)
            {
                return Err(StoreError::CorruptState);
            }
            Ok(None)
        }
    }
}
