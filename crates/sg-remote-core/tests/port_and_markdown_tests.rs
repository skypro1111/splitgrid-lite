mod common;

use chrono::{FixedOffset, TimeZone};
use common::sess_with;
use sg_remote_core::answer::{
    answerable, build_answers, choose_other, cmd_error_text, empty_form, is_question_answered, toggle_question_option,
};
use sg_remote_core::dir_path::{Crumb, join_path, path_crumbs, tilde_path};
use sg_remote_core::markdown::{MdBlock, markdown_blocks, markdown_inline, markdown_inline_plain_text};
use sg_remote_core::protocol::{AgentTask, Answer, Pending, Question, QuestionOption, Resumable, Session, SlashCommand};
use sg_remote_core::relay::{RelayTarget, RelayUrlError, backoff_delay, relay_target};
use sg_remote_core::slash::{
    agent_label, filter_commands, filter_resumable, pick_command, relative_time, resume_prompt, resume_query, short_age, slash_query,
    source_label, with_resume,
};
use sg_remote_core::tasks::{TaskCounts, running_tasks, task_counts, task_elapsed, task_state_label, task_summary};

fn opts(n: usize) -> Vec<QuestionOption> {
    (1..=n)
        .map(|i| QuestionOption {
            label: format!("o{i}"),
            description: None,
        })
        .collect()
}

#[test]
fn answer_form_and_error_text() {
    let single = Question {
        question: "One?".to_string(),
        header: None,
        multi: false,
        options: opts(3),
    };
    let multi = Question {
        question: "Many?".to_string(),
        header: None,
        multi: true,
        options: opts(4),
    };

    let mut f = empty_form(1).remove(0);
    f = toggle_question_option(single.clone(), f, 2);
    f = toggle_question_option(single.clone(), f, 3);
    assert_eq!(f.picks, vec![3]);

    let mut m = empty_form(1).remove(0);
    for n in [4, 1, 2, 4] {
        m = toggle_question_option(multi.clone(), m, n);
    }
    assert_eq!(m.picks, vec![1, 2]);

    let mut form = empty_form(2);
    assert_eq!(build_answers(vec![single.clone(), multi.clone()], form.clone()), None);
    form[0] = toggle_question_option(single.clone(), form[0].clone(), 2);
    assert_eq!(build_answers(vec![single.clone(), multi.clone()], form.clone()), None);
    form[1] = toggle_question_option(multi.clone(), toggle_question_option(multi.clone(), form[1].clone(), 3), 1);
    assert_eq!(
        build_answers(vec![single.clone(), multi.clone()], form),
        Some(vec![
            Answer {
                picks: vec![2],
                other: None,
            },
            Answer {
                picks: vec![1, 3],
                other: None,
            },
        ])
    );

    // Other option
    let mut f = toggle_question_option(single.clone(), empty_form(1).remove(0), 1);
    f = choose_other(f);
    assert!(!is_question_answered(single.clone(), f.clone()));
    f.other_text = "  my own  ".to_string();
    assert_eq!(
        build_answers(vec![single.clone()], vec![f.clone()]),
        Some(vec![Answer {
            picks: vec![],
            other: Some("my own".to_string()),
        }])
    );
    let mut long = f.clone();
    long.other_text = "é".repeat(1025);
    assert!(!is_question_answered(single.clone(), long));
    assert_eq!(
        build_answers(vec![single.clone()], vec![toggle_question_option(single.clone(), f, 3)]),
        Some(vec![Answer {
            picks: vec![3],
            other: None,
        }])
    );

    assert!(answerable(Pending::Question {
        key: Some("k".to_string()),
        questions: vec![single.clone(), multi.clone()],
    }));
    assert!(!answerable(Pending::Question {
        key: None,
        questions: vec![single, multi],
    }));
    assert!(!answerable(Pending::Question {
        key: Some("k".to_string()),
        questions: vec![Question {
            question: "x".to_string(),
            header: None,
            multi: false,
            options: opts(10),
        }],
    }));
    assert!(answerable(Pending::Question {
        key: Some("k".to_string()),
        questions: vec![Question {
            question: "free".to_string(),
            header: None,
            multi: false,
            options: vec![],
        }],
    }));
    assert!(!answerable(Pending::Question {
        key: Some("k".to_string()),
        questions: vec![Question {
            question: "free".to_string(),
            header: None,
            multi: true,
            options: vec![],
        }],
    }));
    assert!(answerable(Pending::Permission {
        key: Some("k".to_string()),
        tool: "Bash".to_string(),
        summary: "ls".to_string(),
        options: None,
    }));
    assert!(!answerable(Pending::Permission {
        key: None,
        tool: "Bash".to_string(),
        summary: "ls".to_string(),
        options: None,
    }));

    assert!(cmd_error_text(Some("stale_pending".to_string())).contains("changed or was already answered"));
    assert!(cmd_error_text(Some("bad_answer".to_string())).contains("doesn't fit"));
    assert!(cmd_error_text(Some("unknown_launcher".to_string())).contains("no longer offers this launcher"));
    assert!(cmd_error_text(Some("unknown_workspace".to_string())).contains("no longer open"));
    assert!(cmd_error_text(Some("unsupported_agent".to_string())).contains("only for Claude Code"));
    assert_eq!(
        cmd_error_text(Some("control is off in this window".to_string())),
        "Control is off in this window."
    );
    assert_eq!(cmd_error_text(Some("Done!".to_string())), "Done!");
    assert!(cmd_error_text(None).contains("refused"));
    assert!(cmd_error_text(Some("  ".to_string())).contains("refused"));
    assert!(cmd_error_text(Some("bad_folder".to_string())).to_lowercase().contains("folder"));
    assert!(cmd_error_text(Some("bad_name: too long".to_string())).contains("1 to 100"));
    assert!(cmd_error_text(Some("session_ended".to_string())).contains("no longer runs"));
    assert!(cmd_error_text(Some("control_disabled".to_string())).contains("Control is off"));
}

#[test]
fn slash_menu_resume_picker_time_and_labels() {
    let cmd = |name: &str, args: Option<&str>| SlashCommand {
        name: name.to_string(),
        description: None,
        source: "builtin".to_string(),
        args: args.map(ToOwned::to_owned),
    };
    let cmd_list: Vec<SlashCommand> = ["clear", "compact", "context", "init", "review", "security-review", "tools:Review-pr"]
        .into_iter()
        .map(|n| cmd(n, None))
        .collect();

    assert_eq!(slash_query(String::new()), None);
    assert_eq!(slash_query("hello /x".to_string()), None);
    assert_eq!(slash_query("/".to_string()), Some(String::new()));
    assert_eq!(slash_query("/rev".to_string()), Some("rev".to_string()));
    assert_eq!(slash_query("/review ".to_string()), None);
    assert_eq!(slash_query("/review\n".to_string()), None);

    assert_eq!(filter_commands(cmd_list.clone(), String::new()), cmd_list);
    assert_eq!(
        filter_commands(cmd_list.clone(), "REV".to_string())
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        vec!["review", "security-review", "tools:Review-pr"]
    );
    assert_eq!(
        filter_commands(cmd_list.clone(), "co".to_string())
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        vec!["compact", "context"]
    );
    assert_eq!(
        filter_commands(cmd_list.clone(), "ont".to_string())
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        vec!["context"]
    );
    assert!(filter_commands(cmd_list.clone(), "zzz".to_string()).is_empty());

    assert_eq!(pick_command("/co".to_string(), cmd("compact", Some("[instructions]"))), "/compact ");
    assert_eq!(pick_command("/co".to_string(), cmd("context", None)), "/context");
    assert_eq!(pick_command("/".to_string(), cmd("review", None)), "/review");
    assert_eq!(pick_command("fix the tests".to_string(), cmd("review", Some("[pr]"))), "/review fix the tests");
    assert_eq!(pick_command("fix the tests".to_string(), cmd("review", None)), "/review fix the tests");
    assert_eq!(pick_command(String::new(), cmd("review", None)), "/review");
    assert_eq!(pick_command("/rev 12".to_string(), cmd("review", None)), "/review 12");
    assert_eq!(source_label(String::new()), "other");
    assert_eq!(source_label("a-very-long-source-name".to_string()), "a-very-long-");

    // Resume
    let entries = vec![
        Resumable {
            id: "a1b2-0001".to_string(),
            title: "Fix the login redirect".to_string(),
            updated_at: 3.0,
            prompts: Some(4),
        },
        Resumable {
            id: "c3d4-0002".to_string(),
            title: "Add CSV export".to_string(),
            updated_at: 2.0,
            prompts: None,
        },
        Resumable {
            id: "e5f6-0003".to_string(),
            title: "Login page copy".to_string(),
            updated_at: 1.0,
            prompts: None,
        },
    ];
    assert_eq!(resume_query("/resume".to_string()), None);
    assert_eq!(resume_query("/resumes ".to_string()), None);
    assert_eq!(resume_query(" /resume ".to_string()), None);
    assert_eq!(resume_query("/resume ".to_string()), Some(String::new()));
    assert_eq!(resume_query("/resume  login ".to_string()), Some("login".to_string()));
    assert_eq!(resume_query("/resume\tcsv".to_string()), Some("csv".to_string()));

    assert_eq!(
        filter_resumable(entries.clone(), "LOGIN".to_string())
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec!["a1b2-0001", "e5f6-0003"]
    );
    assert_eq!(
        filter_resumable(entries.clone(), "c3d4".to_string())
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec!["c3d4-0002"]
    );
    assert!(filter_resumable(entries.clone(), "0002".to_string()).is_empty());
    assert_eq!(resume_prompt(entries[0].clone()), "/resume a1b2-0001");

    assert_eq!(with_resume(cmd_list.clone(), None), cmd_list);
    assert_eq!(
        with_resume(cmd_list, Some(vec![]))
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        vec!["clear", "compact", "context", "init", "resume", "review", "security-review", "tools:Review-pr"]
    );

    // Relative time (UTC+3 = Europe/Kyiv summer time)
    let tz_secs = 3 * 3600;
    let tz = FixedOffset::east_opt(tz_secs).unwrap();
    let at = |y: i32, mo: u32, d: u32, h: u32, mi: u32| -> f64 {
        tz.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap().timestamp_millis() as f64
    };
    let now = at(2026, 6, 10, 15, 0);
    assert_eq!(relative_time(now + 5000.0, now, tz_secs), "just now");
    assert_eq!(relative_time(now - 30_000.0, now, tz_secs), "just now");
    assert_eq!(relative_time(now - 5.0 * 60_000.0, now, tz_secs), "5 min ago");
    assert_eq!(relative_time(at(2026, 6, 10, 9, 30), now, tz_secs), "5 h ago");
    assert_eq!(relative_time(at(2026, 6, 9, 23, 0), now, tz_secs), "yesterday");
    assert_eq!(relative_time(at(2026, 6, 9, 1, 0), now, tz_secs), "yesterday");
    assert_eq!(relative_time(at(2026, 6, 6, 12, 0), now, tz_secs), "4 days ago");
    assert_eq!(relative_time(at(2026, 6, 1, 12, 0), now, tz_secs), "Jun 1");
    assert_eq!(relative_time(at(2025, 12, 24, 0, 0), now, tz_secs), "Dec 24, 2025");
    assert_eq!(relative_time(at(2026, 6, 9, 23, 50), at(2026, 6, 10, 0, 20), tz_secs), "30 min ago");

    assert_eq!(short_age(0.0, 30_000.0), "now");
    assert_eq!(short_age(0.0, 5.0 * 60_000.0), "5m");
    assert_eq!(short_age(0.0, 3.0 * 3_600_000.0), "3h");
    assert_eq!(short_age(0.0, 2.0 * 86_400_000.0), "2d");
    assert_eq!(agent_label("claude".to_string()), "Claude Code");
    assert_eq!(agent_label("gemini".to_string()), "Gemini");
    assert_eq!(agent_label(String::new()), "Agent");
}

#[test]
fn session_tasks_and_dir_paths() {
    let task = |id: &str, kind: &str, state: &str, start: Option<f64>, end: Option<f64>| AgentTask {
        id: id.to_string(),
        kind: kind.to_string(),
        title: id.to_string(),
        state: state.to_string(),
        started_at: start,
        ended_at: end,
        background: None,
        session_id: None,
    };
    let tsess = |tasks: Option<Vec<AgentTask>>, state: &str| -> Session {
        sess_with("s1", |s| {
            s.tasks = tasks;
            s.state = state.to_string();
        })
    };

    let s = tsess(
        Some(vec![
            task("a", "subagent", "running", None, None),
            task("b", "subagent", "running", None, None),
            task("c", "shell", "running", None, None),
            task("d", "shell", "done", None, None),
            task("e", "subagent", "failed", None, None),
        ]),
        "working",
    );
    assert_eq!(
        task_counts(s.clone()),
        TaskCounts {
            subagents: 2,
            shells: 1,
            other: 0,
            finished: 2,
            unknown: 0,
            any_running: true,
        }
    );
    assert_eq!(task_summary(s).as_deref(), Some("2 subagents · 1 shell running · 2 finished"));
    assert_eq!(
        task_summary(tsess(Some(vec![task("a", "shell", "killed", None, None)]), "working")).as_deref(),
        Some("1 finished")
    );
    assert_eq!(
        task_summary(tsess(Some(vec![task("a", "workflow", "running", None, None)]), "working")).as_deref(),
        Some("1 task running")
    );
    assert_eq!(task_summary(tsess(None, "working")), None);
    assert_eq!(task_summary(tsess(Some(vec![]), "working")), None);
    assert!(running_tasks(tsess(None, "working")).is_empty());

    let ended = tsess(Some(vec![task("a", "shell", "running", None, None)]), "ended");
    assert!(running_tasks(ended.clone()).is_empty());
    assert_eq!(
        task_summary(tsess(
            Some(vec![task("a", "shell", "running", None, None), task("b", "shell", "done", None, None)]),
            "ended"
        ))
        .as_deref(),
        Some("1 unknown · 1 finished")
    );
    assert_eq!(task_elapsed(task("a", "shell", "running", Some(0.0), None), 60_000.0, true), None);
    assert_eq!(task_state_label(ended.tasks.as_ref().unwrap()[0].clone(), ended.clone()), "unknown");
    assert_eq!(
        task_state_label(ended.tasks.as_ref().unwrap()[0].clone(), tsess(ended.tasks, "working")),
        "running"
    );

    assert_eq!(task_elapsed(task("a", "shell", "running", Some(1000.0), None), 46_000.0, false).as_deref(), Some("45s"));
    assert_eq!(
        task_elapsed(task("a", "shell", "done", Some(0.0), Some(185_000.0)), 9e9, false).as_deref(),
        Some("3m 05s")
    );
    assert_eq!(
        task_elapsed(task("a", "shell", "done", Some(0.0), Some(3_720_000.0)), 0.0, false).as_deref(),
        Some("1h 02m")
    );
    assert_eq!(task_elapsed(task("a", "shell", "running", Some(50_000.0), None), 10_000.0, false).as_deref(), Some("0s"));
    assert_eq!(task_elapsed(task("a", "shell", "running", None, None), 10_000.0, false), None);
    assert_eq!(task_elapsed(task("a", "shell", "done", Some(5.0), None), 10_000.0, false), None);

    // Dir paths
    assert_eq!(tilde_path("/Users/u".to_string(), Some("/Users/u".to_string())), "~");
    assert_eq!(tilde_path("/Users/u/src/a".to_string(), Some("/Users/u/".to_string())), "~/src/a");
    assert_eq!(tilde_path("/Users/uu".to_string(), Some("/Users/u".to_string())), "/Users/uu");
    assert_eq!(tilde_path("/tmp".to_string(), Some("/".to_string())), "/tmp");
    assert_eq!(tilde_path("/tmp".to_string(), None), "/tmp");
    assert_eq!(join_path("/".to_string(), "tmp".to_string()), "/tmp");
    assert_eq!(join_path("/a".to_string(), "b c".to_string()), "/a/b c");
    assert_eq!(
        path_crumbs("/Users/u/src/a".to_string(), "/Users/u".to_string()),
        vec![
            Crumb { label: "~".to_string(), path: "/Users/u".to_string() },
            Crumb { label: "src".to_string(), path: "/Users/u/src".to_string() },
            Crumb { label: "a".to_string(), path: "/Users/u/src/a".to_string() },
        ]
    );
    assert_eq!(
        path_crumbs("/".to_string(), "/Users/u".to_string()),
        vec![Crumb { label: "/".to_string(), path: "/".to_string() }]
    );
}

#[test]
fn relay_targets_backoff_markdown_and_latex_math() {
    assert_eq!(
        relay_target("https://stream.splitgrid.dev".to_string(), false),
        Ok(RelayTarget::Authenticated {
            socket_url: "wss://stream.splitgrid.dev/ws/viewer".to_string()
        })
    );
    assert_eq!(
        relay_target(" https://relay.example.com:8443/some/path/ ".to_string(), true),
        Ok(RelayTarget::Authenticated {
            socket_url: "wss://relay.example.com:8443/ws/viewer".to_string()
        })
    );
    assert_eq!(
        relay_target("http://localhost:3123".to_string(), true),
        Ok(RelayTarget::Dev {
            socket_url: "ws://localhost:3123/ws/viewer".to_string()
        })
    );
    assert_eq!(relay_target("http://localhost:3123".to_string(), false), Err(RelayUrlError::Insecure));
    assert_eq!(relay_target("http://example.com".to_string(), true), Err(RelayUrlError::Insecure));
    assert_eq!(relay_target("http://localhost.evil.com".to_string(), true), Err(RelayUrlError::Insecure));
    assert_eq!(relay_target(String::new(), true), Err(RelayUrlError::Invalid));
    assert_eq!(relay_target("stream.splitgrid.dev".to_string(), false), Err(RelayUrlError::Invalid));
    assert_eq!(relay_target("ftp://x.dev".to_string(), false), Err(RelayUrlError::Invalid));

    assert_eq!(backoff_delay(1, 0.5), 1.0);
    assert_eq!(backoff_delay(2, 0.5), 2.0);
    assert_eq!(backoff_delay(4, 0.5), 8.0);
    assert_eq!(backoff_delay(5, 0.5), 15.0);
    assert_eq!(backoff_delay(50, 0.5), 15.0);
    assert_eq!(backoff_delay(1, 0.0), 0.75);
    assert_eq!(backoff_delay(5, 0.999).round(), 19.0);

    let md = "# Title\nSome *text*\non two lines.\n\n- one\n- [x] two\n  more of two\n1. first\n> quoted\n> still\n\n```swift\nlet x = 1\n```\n---\n| a | b |\n|---|:-:|\n| 1 | 2 |";
    assert_eq!(
        markdown_blocks(md.to_string()),
        vec![
            MdBlock::Heading { level: 1, text: "Title".to_string() },
            MdBlock::Paragraph { text: "Some *text*\non two lines.".to_string() },
            MdBlock::ListItem { marker: "•".to_string(), text: "one".to_string(), depth: 0 },
            MdBlock::ListItem { marker: "•".to_string(), text: "☑ two\nmore of two".to_string(), depth: 0 },
            MdBlock::ListItem { marker: "1.".to_string(), text: "first".to_string(), depth: 0 },
            MdBlock::Quote { text: "quoted\nstill".to_string() },
            MdBlock::Code { lang: Some("swift".to_string()), text: "let x = 1".to_string() },
            MdBlock::Rule,
            MdBlock::Table { rows: vec![vec!["a".to_string(), "b".to_string()], vec!["1".to_string(), "2".to_string()]] },
        ]
    );
    assert_eq!(
        markdown_blocks("```\nunclosed".to_string()),
        vec![MdBlock::Code { lang: None, text: "unclosed".to_string() }]
    );
    assert_eq!(
        markdown_blocks("#hashtag".to_string()),
        vec![MdBlock::Paragraph { text: "#hashtag".to_string() }]
    );

    // Inline markdown: safe links, bold, images-as-links, raw HTML
    let spans = markdown_inline("see [docs](https://example.com) and [bad](javascript:alert(1)) and **bold**".to_string());
    let links: Vec<String> = spans.iter().filter_map(|s| s.link.clone()).collect();
    assert_eq!(links, vec!["https://example.com"]);
    let plain: String = spans.iter().map(|s| s.text.as_str()).collect();
    assert!(plain.contains("bold") && !plain.contains("**"));
    assert!(spans.iter().any(|s| s.bold && s.text == "bold"));

    let img = markdown_inline("![a cat](https://example.com/cat.png)".to_string());
    assert_eq!(img.iter().map(|s| s.text.as_str()).collect::<String>(), "[image: a cat]");
    assert_eq!(img.iter().filter_map(|s| s.link.clone()).collect::<Vec<_>>(), vec!["https://example.com/cat.png"]);

    assert_eq!(markdown_inline_plain_text("<b>hi</b>".to_string()), "<b>hi</b>");

    // LaTeX math (exact parity with RelayTests.swift!)
    assert_eq!(
        markdown_inline_plain_text("вектор ($\\Delta h_L$) і топ-$k$ та $\\Delta W$".to_string()),
        "вектор (Δh_L) і топ-k та ΔW"
    );
    assert_eq!(
        markdown_inline_plain_text("формула $\\alpha \\cdot x^2 + \\beta_i \\approx \\frac{a}{b}$".to_string()),
        "формула α · x² + βᵢ ≈ a/b"
    );
    assert_eq!(
        markdown_inline_plain_text("простір $\\mathbb{R}^{d \\times k}$ і $\\|x\\|_2$".to_string()),
        "простір ℝ^(d × k) і ‖x‖₂"
    );
    assert_eq!(
        markdown_inline_plain_text("inline \\(\\nabla L\\) too".to_string()),
        "inline ∇L too"
    );
    assert_eq!(
        markdown_inline_plain_text("Costs $5 to $10 per month".to_string()),
        "Costs $5 to $10 per month"
    );
    let code_spans = markdown_inline("run `$PATH` and `$HOME`".to_string());
    assert_eq!(
        code_spans.iter().map(|s| s.text.as_str()).collect::<String>(),
        "run $PATH and $HOME"
    );
    assert!(code_spans.iter().any(|s| s.code && s.text == "$PATH"));

    assert_eq!(
        markdown_blocks("$$\n\\Delta W = A \\cdot B^T\n$$".to_string()),
        vec![MdBlock::Math { rendered: "ΔW = A · Bᵀ".to_string() }]
    );
    assert_eq!(
        markdown_blocks("$$\\sum_{i=1}^{n} x_i$$".to_string()),
        vec![MdBlock::Math { rendered: "∑ᵢ₌₁ⁿ xᵢ".to_string() }]
    );
    assert_eq!(
        markdown_blocks("\\[\\nabla L = 0\\]".to_string()),
        vec![MdBlock::Math { rendered: "∇L = 0".to_string() }]
    );
}
