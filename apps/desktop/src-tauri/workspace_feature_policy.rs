//! Compile-time only policy for the explicit combined workspace candidate.
//! An ordinary or isolated feature build never receives combined authority.

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct WorkspaceFeatures {
    pub marker: bool,
    pub linux: bool,
    pub windows: bool,
    pub macos: bool,
    pub model_runtime: bool,
    pub discovery: bool,
    pub team: bool,
    pub execution: bool,
    pub wave: bool,
    pub linux_project: bool,
    pub windows_project: bool,
    pub mac_metadata: bool,
    pub plugin: bool,
    pub windows_chooser: bool,
    pub mac_chooser: bool,
    // Private smoke/quit/fixture or any storage/tool activation is excluded.
    pub incompatible: bool,
}

impl WorkspaceFeatures {
    pub(crate) fn validate(self, target: &str) -> Result<(), &'static str> {
        let count = usize::from(self.linux) + usize::from(self.windows) + usize::from(self.macos);
        if count > 1 || self.marker != (count == 1) {
            return Err(
                "exactly one explicit platform workspace selector must own the combined marker",
            );
        }
        if !self.marker {
            // Isolated feature policy is independently enforced by build.rs.
            return Ok(());
        }
        if !self.model_runtime
            || !self.discovery
            || !self.team
            || !self.execution
            || !self.wave
            || self.incompatible
        {
            return Err(
                "combined workspace requires existing ordinary team custody; no storage/tool activation",
            );
        }
        let exact = match target {
            "linux" => {
                self.linux
                    && self.linux_project
                    && !self.windows_project
                    && !self.mac_metadata
                    && self.plugin
                    && !self.windows_chooser
                    && !self.mac_chooser
            }
            "windows" => {
                self.windows
                    && !self.linux_project
                    && self.windows_project
                    && !self.mac_metadata
                    && !self.plugin
                    && self.windows_chooser
                    && !self.mac_chooser
            }
            "macos" => {
                self.macos
                    && !self.linux_project
                    && !self.windows_project
                    && self.mac_metadata
                    && !self.plugin
                    && !self.windows_chooser
                    && self.mac_chooser
            }
            _ => false,
        };
        if exact {
            Ok(())
        } else {
            Err("combined workspace platform feature set is exact")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid(target: &str) -> WorkspaceFeatures {
        WorkspaceFeatures {
            marker: true,
            linux: target == "linux",
            windows: target == "windows",
            macos: target == "macos",
            model_runtime: true,
            discovery: true,
            team: true,
            execution: true,
            wave: true,
            linux_project: target == "linux",
            windows_project: target == "windows",
            mac_metadata: target == "macos",
            plugin: target == "linux",
            windows_chooser: target == "windows",
            mac_chooser: target == "macos",
            incompatible: false,
        }
    }

    #[test]
    fn exact_workspace_selectors_and_all_single_field_mutations_fail_closed() {
        assert!(WorkspaceFeatures::default().validate("linux").is_ok());
        assert!(
            WorkspaceFeatures {
                marker: true,
                ..Default::default()
            }
            .validate("linux")
            .is_err()
        );
        assert!(
            WorkspaceFeatures {
                linux: true,
                ..Default::default()
            }
            .validate("linux")
            .is_err()
        );
        for target in ["linux", "windows", "macos"] {
            let good = valid(target);
            assert!(good.validate(target).is_ok());
            for other in ["linux", "windows", "macos", "other"] {
                if target != other {
                    assert!(good.validate(other).is_err());
                }
            }
            let cases = [
                WorkspaceFeatures {
                    marker: !good.marker,
                    ..good
                },
                WorkspaceFeatures {
                    linux: !good.linux,
                    ..good
                },
                WorkspaceFeatures {
                    windows: !good.windows,
                    ..good
                },
                WorkspaceFeatures {
                    macos: !good.macos,
                    ..good
                },
                WorkspaceFeatures {
                    model_runtime: !good.model_runtime,
                    ..good
                },
                WorkspaceFeatures {
                    discovery: !good.discovery,
                    ..good
                },
                WorkspaceFeatures {
                    team: !good.team,
                    ..good
                },
                WorkspaceFeatures {
                    execution: !good.execution,
                    ..good
                },
                WorkspaceFeatures {
                    wave: !good.wave,
                    ..good
                },
                WorkspaceFeatures {
                    linux_project: !good.linux_project,
                    ..good
                },
                WorkspaceFeatures {
                    windows_project: !good.windows_project,
                    ..good
                },
                WorkspaceFeatures {
                    mac_metadata: !good.mac_metadata,
                    ..good
                },
                WorkspaceFeatures {
                    plugin: !good.plugin,
                    ..good
                },
                WorkspaceFeatures {
                    windows_chooser: !good.windows_chooser,
                    ..good
                },
                WorkspaceFeatures {
                    mac_chooser: !good.mac_chooser,
                    ..good
                },
                WorkspaceFeatures {
                    incompatible: true,
                    ..good
                },
            ];
            for bad in cases {
                assert!(bad.validate(target).is_err(), "{target}: {bad:?}");
            }
        }
    }
}
