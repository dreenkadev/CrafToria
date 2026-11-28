mod common;

use common::{TestHarness, wait_for_task_status};
use craftoria::agent::runtime::{PlanningMode, SubmitSessionMessageInput};
use craftoria::agent::session::CreateSessionInput;
use craftoria::core::types::TaskStatus;
use craftoria::providers::adapters::mock::MockTurn;
use craftoria::providers::{TokenUsage, ToolCallRequest};
use craftoria::skills::{
    InstallSkillInput, SkillApprovalStatus, SkillLoadScope, SkillResourceFileInput,
    SkillSourceType, UpdateSkillInput,
};

fn build_large_skill_md(
    name: &str,
    desc: &str,
    trigger: Option<&str>,
    tools: &[&str],
    body_repeat: usize,
) -> String {
    let tools_yaml = if tools.is_empty() {
        "[]".to_string()
    } else {
        format!("[{}]", tools.join(", "))
    };
    let trig_yaml = match trigger {
        Some(t) => format!("triggers: [\"{t}\"]\n"),
        None => String::new(),
    };
    let filler = "Detailed step-by-step instructional token block for Craftoria skill execution. "
        .repeat(body_repeat);
    format!(
        "---\nname: {name}\nversion: 1.0.0\ndescription: {desc}\ncategory: engineering\ntags: [rust, {name}]\n{trig_yaml}required_tools: {tools_yaml}\n---\n# Skill {name}\n\nUNIQUE_BODY_MARKER_{name}\n\n{filler}\n"
    )
}

#[tokio::test]
async fn ac_c2_001_and_ac_c3_001_progressive_disclosure_and_dynamic_loading_lifecycle() {
    let mut h = TestHarness::new(true).await;
    let (_, model_id, mock) = h
        .register_mock_model("mock-c2", "gpt-c2", 32_000, true, false, true)
        .await;
    // Use `prof_trusted` so agent also has `skill_discover` / `skill_load` / `skill_unload` / `skill_read_resource` tools.
    let agent_id = h
        .create_agent("c2-ag", "prof_trusted", None, Some(&model_id))
        .await;

    // Install & enable 10 skills, each with ~2,000-token body (`body_repeat = 160` -> ~11KB ~ 2,700 tokens)
    // and concise 50-token descriptions.
    for i in 1..=10 {
        let name = format!("skill-{i:02}");
        let desc =
            format!("Concise summary for {name} covering automated checks and reporting patterns.");
        let resources = if i == 3 {
            vec![SkillResourceFileInput {
                relative_path: "references/checklist.md".to_string(),
                content: "TIER3_SECRET_CHECKLIST_CONTENT_OK".to_string(),
            }]
        } else {
            vec![]
        };
        let md = build_large_skill_md(
            &name,
            &desc,
            Some(&format!("run {name}")),
            &["read_file"],
            160,
        );
        let outcome = h
            .state
            .skills
            .install_skill(
                "user",
                Some("owner"),
                InstallSkillInput {
                    name: Some(name.clone()),
                    source_type: SkillSourceType::Custom,
                    content_markdown: md,
                    resources,
                    task_id: None,
                },
                None,
                "cor_c2_setup",
            )
            .await
            .unwrap();
        h.state
            .skills
            .update_skill(
                "owner",
                &outcome.skill.id,
                UpdateSkillInput {
                    enabled: Some(true),
                    approval_status: Some(SkillApprovalStatus::Approved),
                    confirm_permissions: true,
                    ..Default::default()
                },
                "cor_c2_enable",
            )
            .await
            .unwrap();
    }

    let session = h
        .state
        .sessions
        .create(
            CreateSessionInput {
                agent_id: agent_id.clone(),
                workspace_id: None,
                title: Some("Progressive Disclosure Session".into()),
            },
            "cor_c2_sess",
        )
        .await
        .unwrap();

    // Turn 1: Ordinary prompt -> ZERO full SKILL.md bodies injected (`AC-C2-001`, `AC-C3-001`)!
    mock.push_text("Ready. I see the 10 skill summaries in the index.");
    let (_, t1) = h
        .state
        .runtime
        .submit_session_message(SubmitSessionMessageInput {
            session_id: session.id.clone(),
            content: "Hello, let's check what we can work on today.".into(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: None,
            planning_mode: PlanningMode::Skip,
            correlation_id: "cor_c2_t1".into(),
        })
        .await
        .unwrap();
    wait_for_task_status(&h.state, &t1.id, &[TaskStatus::Completed]).await;

    let reqs_t1 = mock.recorded_requests();
    let sys_t1 = &reqs_t1[0].messages[0].content;
    assert!(sys_t1.contains("[AVAILABLE SKILLS INDEX]"));
    for i in 1..=10 {
        assert!(sys_t1.contains(&format!("skill-{i:02}")));
        assert!(
            !sys_t1.contains(&format!("UNIQUE_BODY_MARKER_skill-{i:02}")),
            "full SKILL.md body for skill-{i:02} must NOT be present on session start"
        );
    }
    assert!(!sys_t1.contains("TIER3_SECRET_CHECKLIST_CONTENT_OK"));

    // Turn 2: Agent dynamically loads `skill-03` via `skill_load`, reads Tier 3 resource via
    // `skill_read_resource`, sees Tier 2 `[ACTIVE SKILL: skill-03]` on next loop iteration,
    // and unloads via `skill_unload` (`FR-C2-002`, `FR-C2-003`, `FR-C3-002`)!
    let mut evt_rx = h.state.events.subscribe();

    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![ToolCallRequest {
            id: "call_load".into(),
            name: "skill_load".into(),
            arguments: serde_json::json!({ "skill": "skill-03" }),
        }],
        usage: TokenUsage::default(),
    });
    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![ToolCallRequest {
            id: "call_res".into(),
            name: "skill_read_resource".into(),
            arguments: serde_json::json!({
                "skill": "skill-03",
                "path": "references/checklist.md"
            }),
        }],
        usage: TokenUsage::default(),
    });
    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![ToolCallRequest {
            id: "call_unload".into(),
            name: "skill_unload".into(),
            arguments: serde_json::json!({ "skill": "skill-03" }),
        }],
        usage: TokenUsage::default(),
    });
    mock.push_text("Executed skill-03 with Tier 3 resource and unloaded it.");

    let (_, t2) = h
        .state
        .runtime
        .submit_session_message(SubmitSessionMessageInput {
            session_id: session.id.clone(),
            content: "Please help with a standard check.".into(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: None,
            planning_mode: PlanningMode::Skip,
            correlation_id: "cor_c2_t2".into(),
        })
        .await
        .unwrap();
    let done2 = wait_for_task_status(
        &h.state,
        &t2.id,
        &[TaskStatus::Completed, TaskStatus::Failed],
    )
    .await;
    assert_eq!(done2.status, TaskStatus::Completed);

    let reqs_all = mock.recorded_requests();
    // Request index: 0 (t1), 1 (t2 iter1: before load), 2 (t2 iter2: after skill_load!), 3 (t2 iter3: after read_resource), 4 (t2 iter4: after skill_unload!)
    assert_eq!(reqs_all.len(), 5);
    assert!(
        !reqs_all[1].messages[0]
            .content
            .contains("UNIQUE_BODY_MARKER_skill-03")
    );
    assert!(
        reqs_all[2].messages[0]
            .content
            .contains("[ACTIVE SKILL: skill-03]")
    );
    assert!(
        reqs_all[2].messages[0]
            .content
            .contains("UNIQUE_BODY_MARKER_skill-03")
    );
    assert!(
        reqs_all[2].messages[0]
            .content
            .contains("references/checklist.md")
    );
    assert!(
        !reqs_all[2].messages[0]
            .content
            .contains("TIER3_SECRET_CHECKLIST_CONTENT_OK")
    );
    // After skill_unload in iter3, iter4 no longer injects `[ACTIVE SKILL: skill-03]`!
    assert!(
        !reqs_all[4].messages[0]
            .content
            .contains("[ACTIVE SKILL: skill-03]")
    );

    // Verify `skill.loaded` & `skill.unloaded` events emitted
    let mut saw_loaded = false;
    let mut saw_unloaded = false;
    while let Ok(ev) = evt_rx.try_recv() {
        if ev.event_type == "skill.loaded" {
            saw_loaded = true;
        }
        if ev.event_type == "skill.unloaded" {
            saw_unloaded = true;
        }
    }
    assert!(saw_loaded);
    assert!(saw_unloaded);
}

#[tokio::test]
async fn ac_c2_002_refuses_disabled_invalid_unapproved_and_incompatible_skills() {
    let h = TestHarness::new(true).await;
    let restricted_agent = h
        .create_agent("c2-restricted", "prof_restricted", None, None)
        .await;
    let trusted_agent = h
        .create_agent("c2-trusted", "prof_trusted", None, None)
        .await;

    // 1. Disabled / unapproved skill cannot be loaded
    let md_read = build_large_skill_md("read-only-helper", "Read helper", None, &["read_file"], 5);
    let installed = h
        .state
        .skills
        .install_skill(
            "user",
            Some("owner"),
            InstallSkillInput {
                name: None,
                source_type: SkillSourceType::Custom,
                content_markdown: md_read,
                resources: vec![],
                task_id: None,
            },
            None,
            "cor_refuse_1",
        )
        .await
        .unwrap();

    let scope = SkillLoadScope::Session("sess_refuse".into());
    let err_pending = h
        .state
        .skills
        .load_skill(&scope, &trusted_agent, &installed.skill.id, "cor_refuse_1")
        .await
        .unwrap_err();
    assert_eq!(err_pending.error_code(), "SKILL_NOT_APPROVED");

    // 2. Skill requiring `write_file` enabled for trusted, but REFUSED for `prof_restricted` (`I1`/`I2`)!
    let md_write = build_large_skill_md(
        "writer-helper",
        "Writes workspace files",
        None,
        &["write_file"],
        5,
    );
    let writer = h
        .state
        .skills
        .install_skill(
            "user",
            Some("owner"),
            InstallSkillInput {
                name: None,
                source_type: SkillSourceType::Custom,
                content_markdown: md_write,
                resources: vec![],
                task_id: None,
            },
            None,
            "cor_refuse_2",
        )
        .await
        .unwrap();
    h.state
        .skills
        .update_skill(
            "owner",
            &writer.skill.id,
            UpdateSkillInput {
                enabled: Some(true),
                approval_status: Some(SkillApprovalStatus::Approved),
                confirm_permissions: true,
                ..Default::default()
            },
            "cor_refuse_2",
        )
        .await
        .unwrap();

    let err_denied = h
        .state
        .skills
        .load_skill(&scope, &restricted_agent, &writer.skill.id, "cor_refuse_2")
        .await
        .unwrap_err();
    assert_eq!(err_denied.error_code(), "SKILL_PERMISSION_DENIED");

    // Disabled after enabling -> refused
    h.state
        .skills
        .update_skill(
            "owner",
            &writer.skill.id,
            UpdateSkillInput {
                enabled: Some(false),
                ..Default::default()
            },
            "cor_refuse_3",
        )
        .await
        .unwrap();
    let err_disabled = h
        .state
        .skills
        .load_skill(&scope, &trusted_agent, &writer.skill.id, "cor_refuse_3")
        .await
        .unwrap_err();
    assert_eq!(err_disabled.error_code(), "SKILL_DISABLED");
}

#[tokio::test]
async fn c2_missing_file_on_disk_at_load_time_marks_invalid_without_crashing() {
    let h = TestHarness::new(true).await;
    let agent_id = h
        .create_agent("missing-file-ag", "prof_trusted", None, None)
        .await;

    let md = build_large_skill_md(
        "vanishing-skill",
        "File will vanish",
        None,
        &["read_file"],
        3,
    );
    let outcome = h
        .state
        .skills
        .install_skill(
            "user",
            Some("owner"),
            InstallSkillInput {
                name: None,
                source_type: SkillSourceType::Custom,
                content_markdown: md,
                resources: vec![],
                task_id: None,
            },
            None,
            "cor_vanish",
        )
        .await
        .unwrap();
    h.state
        .skills
        .update_skill(
            "owner",
            &outcome.skill.id,
            UpdateSkillInput {
                enabled: Some(true),
                approval_status: Some(SkillApprovalStatus::Approved),
                ..Default::default()
            },
            "cor_vanish",
        )
        .await
        .unwrap();

    // Remove SKILL.md on disk behind the runtime's back
    std::fs::remove_file(&outcome.skill.file_path).unwrap();

    let err = h
        .state
        .skills
        .load_skill(
            &SkillLoadScope::Task("tsk_missing".into()),
            &agent_id,
            &outcome.skill.id,
            "cor_vanish",
        )
        .await
        .unwrap_err();
    assert_eq!(err.error_code(), "SKILL_FILE_MISSING");

    let details = h
        .state
        .skills
        .get_skill_details(&outcome.skill.id)
        .await
        .unwrap();
    assert_eq!(
        details.skill.validation_status,
        craftoria::skills::SkillValidationStatus::Invalid
    );
    assert!(!details.skill.enabled);

    let notif_cnt: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM notifications WHERE target_ref = ?")
            .bind(&outcome.skill.id)
            .fetch_one(h.state.db.read_pool())
            .await
            .unwrap();
    assert_eq!(notif_cnt.0, 1);
}

#[tokio::test]
async fn c3_tier3_resource_blocks_traversal_and_redacts_secrets() {
    let h = TestHarness::new(true).await;
    let agent_id = h.create_agent("tier3-ag", "prof_trusted", None, None).await;

    let runtime_secret = "custom-runtime-secret-token-xyz";
    h.state.redactor.register_secret(runtime_secret);

    let md = build_large_skill_md("res-skill", "Has ref files", None, &["read_file"], 2);
    let out = h
        .state
        .skills
        .install_skill(
            "user",
            Some("owner"),
            InstallSkillInput {
                name: None,
                source_type: SkillSourceType::Custom,
                content_markdown: md,
                resources: vec![SkillResourceFileInput {
                    relative_path: "references/guide.md".to_string(),
                    content: format!("Safe guide plus leaked {runtime_secret}."),
                }],
                task_id: None,
            },
            None,
            "cor_t3",
        )
        .await
        .unwrap();
    h.state
        .skills
        .update_skill(
            "owner",
            &out.skill.id,
            UpdateSkillInput {
                enabled: Some(true),
                approval_status: Some(SkillApprovalStatus::Approved),
                ..Default::default()
            },
            "cor_t3",
        )
        .await
        .unwrap();

    // Valid Tier 3 read scrubs secret
    let res = h
        .state
        .skills
        .read_skill_resource(
            &agent_id,
            "res-skill",
            "references/guide.md",
            None,
            "cor_t3",
        )
        .await
        .unwrap();
    assert!(!res.content.contains(runtime_secret));
    assert!(res.content.contains("[REDACTED]"));

    // Traversal & absolute path rejected
    assert!(
        h.state
            .skills
            .read_skill_resource(&agent_id, "res-skill", "../SKILL.md", None, "cor_t3")
            .await
            .is_err()
    );
    assert!(
        h.state
            .skills
            .read_skill_resource(&agent_id, "res-skill", "/etc/passwd", None, "cor_t3")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn ac_c4_001_discovery_fts5_ranking_filters_and_i1_i2_isolation() {
    let h = TestHarness::new(true).await;
    let restricted_agent = h
        .create_agent("disc-restricted", "prof_restricted", None, None)
        .await;
    let standard_agent = h
        .create_agent("disc-standard", "prof_standard", None, None)
        .await;

    // Install 5 skills covering "sqlite" keyword:
    // 1. Valid + enabled + read_file (compatible with both restricted & standard)
    // 2. Valid + enabled + read_file (also matching)
    // 3. Valid + enabled + write_file (compatible with standard ONLY, denied for restricted!)
    // 4. Valid + DISABLED
    // 5. INVALID (inserted directly as invalid)
    for (name, tools, enable) in [
        ("sqlite-inspector", vec!["read_file"], true),
        ("sqlite-indexer", vec!["read_file"], true),
        ("sqlite-migrator", vec!["write_file"], true),
        ("sqlite-disabled", vec!["read_file"], false),
    ] {
        let md = build_large_skill_md(
            name,
            &format!("SQLite database helper {name}"),
            None,
            &tools,
            2,
        );
        let res = h
            .state
            .skills
            .install_skill(
                "user",
                Some("owner"),
                InstallSkillInput {
                    name: Some(name.to_string()),
                    source_type: SkillSourceType::Custom,
                    content_markdown: md,
                    resources: vec![],
                    task_id: None,
                },
                None,
                "cor_c4",
            )
            .await
            .unwrap();
        if enable {
            h.state
                .skills
                .update_skill(
                    "owner",
                    &res.skill.id,
                    UpdateSkillInput {
                        enabled: Some(true),
                        approval_status: Some(SkillApprovalStatus::Approved),
                        ..Default::default()
                    },
                    "cor_c4",
                )
                .await
                .unwrap();
        }
    }

    // 5th skill: invalid in DB
    let mut tx = h.state.db.begin_write().await.unwrap();
    sqlx::query(
        r#"
        INSERT INTO skills (
            id, name, version, description, source_type, file_path,
            metadata_json, validation_status, approval_status, enabled
        ) VALUES ('sk_invalid_5', 'sqlite-broken', '0.1.0', 'SQLite invalid skill', 'custom', '/tmp/missing.md', '{}', 'invalid', 'approved', 1)
        "#,
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    // Standard agent discovers 3 valid/enabled/approved skills (excludes disabled & invalid)
    let std_hits = h
        .state
        .skills
        .discover_for_agent(&standard_agent, Some("sqlite"), None, None, 20)
        .await
        .unwrap();
    let std_names: Vec<&str> = std_hits.iter().map(|x| x.summary.name.as_str()).collect();
    assert_eq!(std_names.len(), 3);
    assert!(std_names.contains(&"sqlite-inspector"));
    assert!(std_names.contains(&"sqlite-indexer"));
    assert!(std_names.contains(&"sqlite-migrator"));
    assert!(!std_names.contains(&"sqlite-disabled"));
    assert!(!std_names.contains(&"sqlite-broken"));

    // Restricted agent excludes `sqlite-migrator` (requires `write_file` denied by `prof_restricted`)!
    let res_hits = h
        .state
        .skills
        .discover_for_agent(&restricted_agent, Some("sqlite"), None, None, 20)
        .await
        .unwrap();
    let res_names: Vec<&str> = res_hits.iter().map(|x| x.summary.name.as_str()).collect();
    assert_eq!(res_names.len(), 2);
    assert!(!res_names.contains(&"sqlite-migrator"));

    // Adversarial FTS5 syntax does not error and zero matches returns empty cleanly
    let adv = h
        .state
        .skills
        .discover_for_agent(
            &standard_agent,
            Some("sqlite:OR (\"unclosed * ^"),
            None,
            None,
            20,
        )
        .await
        .unwrap();
    assert_eq!(adv.len(), 3);

    let zero = h
        .state
        .skills
        .discover_for_agent(&standard_agent, Some("??? --- ***"), None, None, 20)
        .await
        .unwrap();
    assert!(zero.is_empty());
}
