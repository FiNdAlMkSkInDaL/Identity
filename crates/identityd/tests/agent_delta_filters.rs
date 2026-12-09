use identityd::{delta::extract_agent_delta, identity::IdentityStore, workspace::IdentityPaths};
use serde_json::{json, Value};
use std::{
    env, fs, io,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

struct TestWorkspace {
    path: PathBuf,
}

impl TestWorkspace {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let index = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                env::temp_dir().join(format!("identity-filter-{}-{index}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self { path },
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("could not create {}: {error}", path.display()),
            }
        }
    }
}

impl Drop for TestWorkspace {
    fn drop(&mut self) {
        let result = fs::remove_dir_all(&self.path);
        if !std::thread::panicking() {
            result.unwrap();
        }
    }
}

#[test]
fn unsupported_inspection_filters_fail_before_workspace_setup() {
    let temp = TestWorkspace::new();
    let node = "550e8400-e29b-41d4-a716-446655440000";
    let cases: &[(&str, &[&str], &str)] = &[
        ("agent-delta-list", &["--node-id", node], "--node-id"),
        (
            "agent-delta-show",
            &["--node-id", node, "--state", "paid"],
            "--state",
        ),
        (
            "agent-delta-stats",
            &["--relationship", "OUTCOME_FOR"],
            "--relationship",
        ),
        ("agent-delta-summary", &["--review-onyl"], "--review-onyl"),
        ("agent-delta-edges", &["--soruce", "billing"], "--soruce"),
        ("agent-delta-list", &["--state=paid"], "--state"),
        (
            "agent-delta-list",
            &["--state", "paid", "extra"],
            "unexpected positional argument",
        ),
    ];

    let mut failures = Vec::new();
    for (index, &(command, args, diagnostic)) in cases.iter().enumerate() {
        let root = temp.path.join(index.to_string());
        let output = Command::new(env!("CARGO_BIN_EXE_identityd"))
            .arg("--root")
            .arg(&root)
            .arg(command)
            .args(args)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        if output.status.success()
            || !output.stdout.is_empty()
            || !stderr.contains(diagnostic)
            || root.exists()
        {
            failures.push(format!(
                "{command} {args:?}: status={}, workspace_created={}, stderr={stderr}",
                output.status,
                root.exists()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn reviewed_non_latin_entity_survives_commit_display_and_filtering() {
    let workspace = TestWorkspace::new();
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_identityd"))
            .arg("--root")
            .arg(&workspace.path)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let commit = |entity: &str| {
        let candidate = json!({
            "schema_version": 1,
            "source": "agent-delta:test",
            "outcome_state": "OBSERVED",
            "summary": "Reviewed project update.",
            "entities": [entity],
            "attributes": [],
            "requires_review": false,
            "review_required_categories": [],
        });
        run(&[
            "agent-delta-commit",
            "--candidate-json",
            &candidate.to_string(),
            "--json",
        ])
    };
    let receipt = commit("東京");
    commit("東京都");

    let id = receipt["node_id"].as_str().unwrap();
    let shown = run(&["agent-delta-show", "--node-id", id]);
    assert_eq!(shown[0]["entities"], json!(["東京"]));
    assert_eq!(
        shown[0]["structured_attributes"]["entities"],
        json!(["東京"])
    );
    let filtered = |command| {
        run(&[
            command, "--entity", "東京", "--source", "test", "--state", "observed", "--limit", "10",
        ])
    };
    let listed = filtered("agent-delta-list");
    assert_eq!(listed, shown);
    let stats = filtered("agent-delta-stats");
    assert_eq!(stats["counted_deltas"], listed.as_array().unwrap().len());
    assert_eq!(filtered("agent-delta-summary"), stats);
    assert_eq!(run(&["agent-delta-list", "--entity", "大阪"]), json!([]));
}

#[test]
fn agent_delta_edge_filter_round_trips_displayed_relationships() {
    let workspace = TestWorkspace::new();
    let paths = IdentityPaths::from_root(workspace.path.clone());
    paths.ensure().unwrap();
    let store = IdentityStore::open(&paths).unwrap();
    let insert_outcome = |text| {
        let event = extract_agent_delta(text, None)
            .unwrap()
            .to_cleaned_event()
            .unwrap();
        store.insert_memory_from_cleaned(&event).unwrap()
    };
    let source = insert_outcome("Completed Acme Capital update.");
    let target = insert_outcome("Completed Orbit Partners update.");
    let source_uid = store.node_uid_for_memory_id(source).unwrap().unwrap();
    for label in ["CUSTOM_TYPE", "related-to", "unlisted label", "references"] {
        store.upsert_edge(source, target, label, 0.75).unwrap();
    }
    drop(store);

    let store = IdentityStore::open(&paths).unwrap();
    let query = |limit, relationship: Option<&str>| -> Value {
        let json = store
            .export_agent_delta_edges_json_filtered(limit, Some(&source_uid), relationship)
            .unwrap();
        serde_json::from_str(&json).unwrap()
    };
    let unfiltered = query(100, None);
    for label in ["RELATED_TO", "UNKNOWN"] {
        let displayed = unfiltered["edges"]
            .as_array()
            .unwrap()
            .iter()
            .find(|edge| edge["relationship_type"] == label)
            .unwrap();
        // The newer REFERENCES edge would consume the only slot if filtering happened late.
        let filtered = query(1, displayed["relationship_type"].as_str());
        assert_eq!(
            filtered["edges"].as_array().unwrap().as_slice(),
            std::slice::from_ref(displayed),
            "filtering by the displayed {label} should find the stored edge"
        );
    }
    assert_eq!(query(100, Some("UNKNOWN"))["counted_edges"], 2);
    let custom = query(100, Some("CUSTOM_TYPE"));
    assert_eq!(custom["counted_edges"], 1);
    assert_eq!(custom["edges"][0]["relationship_type"], "UNKNOWN");
    assert_eq!(query(100, Some("UNLISTED_LABEL"))["counted_edges"], 0);
}
