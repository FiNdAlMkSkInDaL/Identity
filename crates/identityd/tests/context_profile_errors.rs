use std::{env, fs, process::Command, time::SystemTime};

#[test]
fn context_profile_errors_report_the_problem_without_echoing_input() {
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = env::temp_dir().join(format!(
        "identity-profile-errors-{}-{stamp}",
        std::process::id()
    ));
    fs::create_dir(&root).unwrap();
    let fixture = "api_key=synthetic-review-only";
    let command = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_identityd"))
            .arg("--root")
            .arg(&root)
            .args(args)
            .output()
            .unwrap()
    };
    let missing = command(&["context-now", "--preview", "--project", fixture]);
    let no_value = command(&["context-now", "--preview", "--project"]);
    let malformed = serde_json::json!([{
        "name": "Example", "window_filters": [], "memory_query_terms": [], "guardrails": fixture
    }]);
    fs::write(root.join("projects.json"), malformed.to_string()).unwrap();
    let invalid = command(&["context-now", "--preview"]);
    fs::remove_dir_all(&root).unwrap();

    for (output, expected) in [
        (missing, "project profile not found"),
        (no_value, "missing --project value"),
        (invalid, "projects.json at line 1, column "),
    ] {
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains(expected));
        assert!(!error.contains(fixture));
    }
}
