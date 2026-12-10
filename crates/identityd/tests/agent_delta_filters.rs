use identityd::{
    context_builder::build_identity_context, context_snapshot::ContextSnapshot,
    delta::extract_agent_delta, identity::IdentityStore, project_profile::ProjectProfile,
    transit::CleanedEvent, workspace::IdentityPaths,
};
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

    fn run_text(&self, args: &[&str]) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_identityd"))
            .arg("--root")
            .arg(&self.path)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    fn run_json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.run_text(args)).unwrap()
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
        workspace.run_json(&[
            "agent-delta-commit",
            "--candidate-json",
            &candidate.to_string(),
            "--json",
        ])
    };
    let receipt = commit("東京");
    commit("東京都");

    let id = receipt["node_id"].as_str().unwrap();
    let shown = workspace.run_json(&["agent-delta-show", "--node-id", id]);
    assert_eq!(shown[0]["entities"], json!(["東京"]));
    assert_eq!(
        shown[0]["structured_attributes"]["entities"],
        json!(["東京"])
    );
    let filtered = |command| {
        workspace.run_json(&[
            command, "--entity", "東京", "--source", "test", "--state", "observed", "--limit", "10",
        ])
    };
    let listed = filtered("agent-delta-list");
    assert_eq!(listed, shown);
    let stats = filtered("agent-delta-stats");
    assert_eq!(stats["counted_deltas"], listed.as_array().unwrap().len());
    assert_eq!(filtered("agent-delta-summary"), stats);
    assert_eq!(
        workspace.run_json(&["agent-delta-list", "--entity", "大阪"]),
        json!([])
    );
}

#[test]
fn orchard_hotkey_slice_and_prompt_recall_the_corrected_schedule() {
    let workspace = TestWorkspace::new();
    let paths = IdentityPaths::from_root(workspace.path.clone());
    let snapshot = ContextSnapshot {
        process_name: "editor".into(),
        window_title: "Orchard Project review schedule".into(),
        focused_text: None,
    };
    let context_block = |limit| {
        build_identity_context(&paths, &snapshot, None, limit)
            .unwrap()
            .to_context_block()
    };
    let commit = |summary: &str, attributes: Value| {
        let candidate = json!({
            "schema_version": 1,
            "source": "agent-delta:test",
            "outcome_state": "UPDATED",
            "summary": summary,
            "entities": ["Orchard Project"],
            "attributes": attributes,
            "requires_review": false,
            "review_required_categories": [],
        });
        let receipt = workspace.run_json(&[
            "agent-delta-commit",
            "--candidate-json",
            &candidate.to_string(),
            "--json",
        ]);
        receipt["node_id"].as_str().unwrap().to_owned()
    };

    let monday_id = commit(
        "Set the Orchard Project review schedule to Monday.",
        json!([
            {"key": "review_day", "value": "Monday"},
            {"key": "cadence", "value": "weekly"}
        ]),
    );
    let initial = context_block(3);
    assert!(initial.contains("review_day=Monday"), "{initial}");
    assert!(initial.contains("cadence=weekly"), "{initial}");

    commit(
        "Changed the review day for Orchard Project.",
        json!([{"key": "review_day", "value": "Tuesday"}]),
    );
    // The hotkey uses three facts. A one-fact budget still needs the complete schedule.
    for limit in [3, 1] {
        let limit_arg = limit.to_string();
        let intent = &snapshot.window_title;
        let preview =
            workspace.run_text(&["slice-preview", "--intent", intent, "--limit", &limit_arg]);
        let task = "Prepare the review agenda.";
        let package = workspace.run_text(&[
            "prompt-package",
            "--intent",
            intent,
            "--limit",
            &limit_arg,
            "--prompt",
            task,
        ]);
        assert_eq!(package.trim_end().lines().last(), Some(task));
        for (surface, corrected) in [
            ("hotkey", context_block(limit)),
            ("slice-preview", preview),
            ("prompt-package", package),
        ] {
            assert!(
                corrected.contains("review_day=Tuesday"),
                "{surface}: {corrected}"
            );
            assert!(
                corrected.contains("cadence=weekly"),
                "{surface}: {corrected}"
            );
            assert!(!corrected.contains("Monday"), "{surface}: {corrected}");
        }
    }
    let original = workspace.run_json(&["agent-delta-show", "--node-id", &monday_id]);
    assert_eq!(original[0]["node_id"], monday_id);
    assert_eq!(
        original[0]["delta_attributes"],
        json!({"review_day": "Monday", "cadence": "weekly"})
    );
}

#[test]
fn hotkey_ranks_shared_project_notes_by_their_strongest_match() {
    let workspace = TestWorkspace::new();
    let paths = IdentityPaths::from_root(workspace.path.clone());
    paths.ensure().unwrap();
    let store = IdentityStore::open(&paths).unwrap();
    let pooling = "Identity uses attention-mask mean pooling for MiniLM token vectors.";
    let notes = [
        pooling,
        "Identity limits the Windows clipboard block to 8000 UTF-16 units.",
        "The clipboard block keeps guardrails whole when trimming for size.",
        "The clipboard block carries project guardrails before retrieved facts.",
        "Identity accepts explicit reviewed updates through the agent-delta commands.",
    ];
    for (id, note) in (1..).zip(notes) {
        store
            .insert_memory_from_cleaned(&CleanedEvent {
                id,
                captured_event_id: id,
                source: "manual".into(),
                cleaned_content: note.into(),
                content_hash: format!("note-{id}"),
                cleaned_at_ms: id,
                promoted_at_ms: None,
            })
            .unwrap();
    }
    let snapshot = ContextSnapshot {
        process_name: "code".into(),
        window_title: "MiniLM token vectors attention-mask mean pooling - Identity".into(),
        focused_text: None,
    };
    for terms in [
        ["Identity", "clipboard block"],
        ["clipboard block", "Identity"],
    ] {
        let profile = ProjectProfile {
            name: "Identity".into(),
            window_filters: vec!["Identity".into()],
            memory_query_terms: terms.map(str::to_owned).into(),
            guardrails: vec![],
        };
        let facts = build_identity_context(&paths, &snapshot, Some(&profile), 3)
            .unwrap()
            .facts;
        assert_eq!(
            facts.first().map(String::as_str),
            Some(pooling),
            "{terms:?}: {facts:?}"
        );
        assert_eq!(facts.iter().filter(|&fact| fact == pooling).count(), 1);
    }
}

#[test]
fn hotkey_uses_the_focused_question_to_resume_work_in_the_same_window() {
    let workspace = TestWorkspace::new();
    let migration = "On the first open, Identity re-embeds each node from its stored text and records the pooling version.";
    let reference = "The verifier compares all 384 persisted floats per note against independent inference on the same token IDs.";
    for note in [
        migration,
        "Fix MiniLM attention-mask pooling and migrate existing ONNX workspaces",
        "Make identityd lean by default and harden hotkey capture",
        "The Windows launchers also capture foreground-window activity periodically.",
        reference,
    ] {
        workspace.run_text(&["ingest", "--source", "manual", "--content", note]);
    }
    workspace.run_text(&["process-once"]);
    workspace.run_text(&["promote-once"]);

    let paths = IdentityPaths::from_root(workspace.path.clone());
    let profile = ProjectProfile {
        name: "Identity".into(),
        window_filters: vec!["Identity".into()],
        memory_query_terms: vec!["Identity".into()],
        guardrails: vec![],
    };
    let mut snapshot = ContextSnapshot {
        process_name: "code".into(),
        window_title: "Identity — workspace notes".into(),
        focused_text: None,
    };
    let recall = |snapshot: &ContextSnapshot| {
        build_identity_context(&paths, snapshot, Some(&profile), 3).unwrap()
    };
    let title_facts = recall(&snapshot).facts;
    assert!(title_facts.iter().any(|fact| fact == migration));
    assert!(!title_facts.iter().any(|fact| fact == reference));

    snapshot.focused_text =
        Some("What does the verifier compare for each note, and against what reference?".into());
    let facts = recall(&snapshot).facts;
    assert_eq!(
        facts.first().map(String::as_str),
        Some(reference),
        "{facts:?}"
    );
    assert_eq!(facts.iter().filter(|&fact| fact == reference).count(), 1);
}

#[test]
fn unsafe_matches_do_not_use_the_current_context_limit() {
    let workspace = TestWorkspace::new();
    let safe = "Orchard meets weekly.";
    let blocked = "Orchard Orchard Orchard password policy reminder.";
    for content in [safe, blocked] {
        workspace.run_text(&["ingest", "--source", "manual", "--content", content]);
    }
    workspace.run_text(&["process-once", "--limit", "2"]);
    workspace.run_text(&["promote-once", "--limit", "2"]);
    let history = workspace.run_text(&["memory-search", "--query", "Orchard", "--limit", "1"]);
    assert!(
        history.contains(blocked) && !history.contains(safe),
        "{history}"
    );

    let snapshot = ContextSnapshot {
        window_title: "Orchard".into(),
        ..Default::default()
    };
    let paths = IdentityPaths::from_root(workspace.path.clone());
    let hotkey = build_identity_context(&paths, &snapshot, None, 1).unwrap();
    assert_eq!(hotkey.facts, [safe]);
    let preview = workspace.run_text(&["slice-preview", "--intent", "Orchard", "--limit", "1"]);
    let package = workspace.run_text(&[
        "prompt-package",
        "--intent",
        "Orchard",
        "--limit",
        "1",
        "--prompt",
        "Make an agenda.",
    ]);
    for output in [preview, package] {
        assert!(
            output.contains(safe) && !output.contains(blocked),
            "{output}"
        );
    }
}

#[test]
fn hotkey_checks_complete_reviewed_attributes_with_folded_whitespace() {
    let snapshot = ContextSnapshot {
        window_title: "Orchard settings".into(),
        ..Default::default()
    };
    // The second field crosses the historical export's 240-character display limit.
    let long_value = format!("{}Authorization:\u{a0}Bearer x", "a".repeat(220));
    for (key, value) in [
        ("authorization", "Bearer\u{a0}example-only"),
        ("note", long_value.as_str()),
    ] {
        let workspace = TestWorkspace::new();
        let candidate = json!({
            "schema_version": 1,
            "source": "agent-delta:test",
            "outcome_state": "OBSERVED",
            "summary": "Reviewed Orchard settings.",
            "entities": ["Orchard"],
            "attributes": [{"key": key, "value": value}],
            "requires_review": false,
            "review_required_categories": [],
        });
        workspace.run_json(&[
            "agent-delta-commit",
            "--candidate-json",
            &candidate.to_string(),
            "--json",
        ]);
        let context = build_identity_context(
            &IdentityPaths::from_root(workspace.path.clone()),
            &snapshot,
            None,
            3,
        )
        .unwrap();
        assert!(
            context.facts.is_empty(),
            "the {key} fact reached the clipboard builder"
        );
    }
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
