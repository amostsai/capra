//! Pure Windows process policy; tested on every build host.
use super::{AudioMode, AudioOptions};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Clone, Deserialize)]
pub(super) struct Process {
    pub pid: u32,
    pub parent: u32,
    pub path: String,
    pub name: String,
    pub active: bool,
}
impl Process {
    pub fn id(&self) -> String {
        format!("exe:{}", self.path.to_lowercase())
    }
}
pub(super) fn roots(options: &AudioOptions, all: &[Process]) -> Result<BTreeSet<u32>, String> {
    let by_pid: BTreeMap<_, _> = all.iter().map(|p| (p.pid, p)).collect();
    let matching: BTreeSet<_> = all
        .iter()
        .filter(|p| !p.path.is_empty() && options.applications.contains(&p.id()))
        .map(|p| p.pid)
        .collect();
    // Remove any chosen process with another chosen ancestor.
    let roots: BTreeSet<_> = matching
        .iter()
        .copied()
        .filter(|pid| {
            let mut parent = by_pid.get(pid).and_then(|p| by_pid.get(&p.parent)).copied();
            let mut seen = BTreeSet::new();
            while let Some(p) = parent {
                if !seen.insert(p.pid) {
                    break;
                }
                if matching.contains(&p.pid) {
                    return false;
                }
                parent = by_pid.get(&p.parent).copied();
            }
            true
        })
        .collect();
    if options.mode == AudioMode::Exclude {
        if options.applications.iter().collect::<BTreeSet<_>>().len() != 1 {
            return Err("Windows 此版本僅支援排除一個執行中的應用程式樹；多選排除尚未支援".into());
        }
        if roots.len() != 1 {
            return Err(
                "Windows 排除需要唯一且仍在執行的應用程式樹；目標不存在或有多個獨立程序".into(),
            );
        }
    }
    Ok(roots)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn p(pid: u32, parent: u32, path: &str) -> Process {
        Process {
            pid,
            parent,
            path: path.into(),
            name: path.into(),
            active: false,
        }
    }
    #[test]
    fn includes_deduplicate_process_trees() {
        let all = vec![
            p(10, 1, "App.exe"),
            p(11, 10, "App.exe"),
            p(12, 11, "Helper.exe"),
            p(20, 1, "Other.exe"),
        ];
        let o = AudioOptions {
            mode: AudioMode::Include,
            applications: vec!["exe:app.exe".into(), "exe:helper.exe".into()],
        };
        assert_eq!(roots(&o, &all).unwrap(), BTreeSet::from([10]));
    }
    #[test]
    fn exclusions_reject_absent_ambiguous_or_multiple_targets() {
        let mut o = AudioOptions {
            mode: AudioMode::Exclude,
            applications: vec!["exe:app.exe".into()],
        };
        assert!(roots(&o, &[]).is_err());
        assert!(roots(&o, &[p(10, 1, "App.exe"), p(20, 1, "App.exe")]).is_err());
        assert_eq!(
            roots(&o, &[p(10, 1, "App.exe"), p(11, 10, "App.exe")]).unwrap(),
            BTreeSet::from([10])
        );
        o.applications.push("exe:other.exe".into());
        assert!(roots(&o, &[p(10, 1, "App.exe"), p(20, 1, "Other.exe")]).is_err());
    }
}
