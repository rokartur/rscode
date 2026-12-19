//! Headless commands dispatched before desktop initialization.
use crate::{goal, harness, team};
use serde_json::json;
use std::path::Path;

const USAGE: &str = "Usage: agentrust cli team status <workspace> | goal status <workspace> [--mission ID] | swarm run <workspace> --mission ID --workers @path.json [--untrusted]";

pub fn run(args: &[String]) -> Result<(), String> {
    let [group, action, workspace, flags @ ..] = args else {
        return Err(USAGE.into());
    };
    let root = Path::new(workspace);
    if !root.is_dir() {
        return Err(format!("not a directory: {workspace}"));
    }
    let mut flags = flags.iter().map(String::as_str);
    let mut mission = None;
    let mut workers = None;
    let mut untrusted = false;
    while let Some(flag) = flags.next() {
        match flag {
            "--mission" if mission.is_none() => {
                mission = Some(
                    flags
                        .next()
                        .filter(|s| !s.trim().is_empty() && !s.starts_with("--"))
                        .ok_or(USAGE)?,
                )
            }
            "--workers" if workers.is_none() => {
                workers = Some(
                    flags
                        .next()
                        .and_then(|s| s.strip_prefix('@'))
                        .filter(|s| !s.is_empty())
                        .ok_or(USAGE)?,
                )
            }
            "--untrusted" if !untrusted => untrusted = true,
            _ => return Err(USAGE.into()),
        }
    }
    match (group.as_str(), action.as_str()) {
        ("team", "status") if workers.is_none() && !untrusted => {
            let mut dirs = Vec::new();
            if let Some(id) = mission {
                dirs.push(team::mission_dir(root, id));
            } else {
                for entry in std::fs::read_dir(team::teams_root(root)).map_err(|e| e.to_string())? {
                    let entry = entry.map_err(|e| e.to_string())?;
                    if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                        dirs.push(entry.path());
                    }
                }
                dirs.sort();
            }
            for dir in dirs {
                let meta = team::read_meta(&dir)?;
                let board = team::read_since(&dir, 0)?;
                println!("{}", json!({"meta":meta,"board":board}));
            }
        }
        ("goal", "status") if workers.is_none() && !untrusted => {
            let dir = mission.map_or_else(
                || goal::goal_dir(root, "default"),
                |id| team::mission_dir(root, id),
            );
            println!("{}", goal::goal_status(&dir)?);
        }
        ("swarm", "run") => {
            let report = harness::run_swarm_from_file(
                root,
                mission.ok_or(USAGE)?,
                Path::new(workers.ok_or(USAGE)?),
                untrusted,
            )?;
            println!("{report}");
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}
