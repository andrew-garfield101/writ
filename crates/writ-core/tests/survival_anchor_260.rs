//! Findings 260, 261 and 262: the seal walk the survival tier uses.
//! `store_seals` collects the same seals as `Repository::log_all` (one walk since 262,
//! stopping at a seal already collected), and a seal gc removed is reported, not a
//! failure, by both.
//! The CLI scenarios (anchor, run kinds, forced full runs) are Bri's, in
//! `crates/writ-cli/tests/survival_260.rs`.

use std::collections::BTreeSet;
use std::fs;

use tempfile::tempdir;

use writ_core::convergence::survival::store_seals;
use writ_core::seal::{AgentIdentity, AgentType, TaskStatus, Verification};
use writ_core::spec::Spec;
use writ_core::Repository;

fn seal(repo: &Repository, agent: &str, spec: &str, path: &str) -> String {
    repo.seal_paths(
        AgentIdentity {
            id: agent.to_string(),
            agent_type: AgentType::Agent,
        },
        format!("{agent} work"),
        Some(spec.to_string()),
        TaskStatus::InProgress,
        Verification::default(),
        &[path.to_string()],
        false,
    )
    .unwrap()
    .id
}

/// Three specs, interleaved seals, so spec chains share ancestors.
fn store() -> (tempfile::TempDir, Repository, Vec<String>) {
    let dir = tempdir().unwrap();
    let repo = Repository::init(dir.path()).unwrap();
    for id in ["sa", "sb", "sc"] {
        repo.add_spec(&Spec::new(id.into(), id.into(), String::new()))
            .unwrap();
    }
    let mut ids = Vec::new();
    for round in 0..3 {
        for (agent, spec) in [("alpha", "sa"), ("bravo", "sb"), ("carol", "sc")] {
            let path = format!("{spec}.txt");
            fs::write(dir.path().join(&path), format!("{agent} {round}\n")).unwrap();
            ids.push(seal(&repo, agent, spec, &path));
        }
    }
    (dir, repo, ids)
}

fn id_set(seals: &[writ_core::seal::Seal]) -> BTreeSet<String> {
    seals.iter().map(|s| s.id.clone()).collect()
}

#[test]
fn f260_store_seals_collects_what_log_all_collects() {
    let (_dir, repo, ids) = store();
    let (seals, missing) = store_seals(&repo).unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    assert_eq!(id_set(&seals), id_set(&repo.log_all().unwrap()));
    assert_eq!(seals.len(), id_set(&seals).len(), "no seal twice");
    assert!(ids.iter().all(|id| id_set(&seals).contains(id)));
}

#[test]
fn f261_a_seal_gc_removed_is_reported_not_a_failure() {
    let (_dir, repo, ids) = store();
    // The first round's seal of sb: later seals of every spec descend from it.
    let gone = &ids[1];
    fs::remove_file(repo.writ_dir().join("seals").join(format!("{gone}.json"))).unwrap();
    // Finding 262: log_all no longer fails either; it lists the same seals.
    let listed = repo
        .log_all()
        .expect("262: log_all never fails on a removed seal");
    let (seals, missing) = store_seals(&repo).unwrap();
    assert_eq!(missing, vec![gone.clone()]);
    assert!(!id_set(&seals).contains(gone));
    // Every seal after the removed one is still collected.
    for id in &ids[2..] {
        assert!(id_set(&seals).contains(id), "{id} still collected");
    }
    assert_eq!(
        id_set(&listed),
        id_set(&seals),
        "262: log_all lists the same seals"
    );
}

/// Sprint 12 item 2 (design section 3 rule 5): a seal made in another
/// workspace (a git worktree's, in 0.4.8) is on that workspace's chain, not
/// this checkout's; survival collects it whichever checkout runs.
#[test]
fn worktree_rule5_store_seals_collects_every_workspaces_chain() {
    let (dir, repo, ids) = store();
    repo.create_workspace("wsx", None, None).unwrap();
    repo.add_spec(&Spec::new("sw".into(), "sw".into(), String::new()))
        .unwrap();
    let ws = Repository::open_workspace(dir.path(), "wsx").unwrap();
    fs::write(dir.path().join("sw.txt"), "in the other workspace\n").unwrap();
    let other = seal(&ws, "wkr", "sw", "sw.txt");
    assert!(
        !id_set(&repo.log_all().unwrap()).contains(&other),
        "fixture: main's log_all does not walk the other workspace"
    );
    let (seals, missing) = store_seals(&repo).unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    let got = id_set(&seals);
    assert!(got.contains(&other), "rule 5: the other workspace's seal");
    assert!(ids.iter().all(|id| got.contains(id)), "and every seal here");
    assert_eq!(seals.len(), got.len(), "no seal twice");
    // From the other workspace, the same set.
    let (from_ws, _) = store_seals(&ws).unwrap();
    assert_eq!(
        id_set(&from_ws),
        got,
        "the same history from either checkout"
    );
}
