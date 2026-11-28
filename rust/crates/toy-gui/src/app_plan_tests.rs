use super::*;
use crate::test_support::Project;
use crate::worker::{PlanStep, PlanStepStatus};
use std::sync::mpsc;

fn step(title: &str, status: PlanStepStatus) -> PlanStep {
    PlanStep {
        id: String::new(),
        title: title.into(),
        status,
    }
}

#[test]
fn plan_requires_approval_then_updates_status_without_rewriting_titles() {
    let project = Project::new();
    let mut app = app(&project);
    let _tx = task(&mut app, &project.0, "seed");
    let key = (project.0.clone(), "seed".to_string());

    let (reply, receiver) = mpsc::channel();
    app.handle_plan_request(
        &key,
        vec![
            step("first", PlanStepStatus::Pending),
            step("second", PlanStepStatus::Pending),
        ],
        reply,
    );
    assert_eq!(app.pending_plans.len(), 1);
    assert!(receiver.try_recv().is_err(), "首次提交必须等待用户批准");

    app.resolve_plan_approval(true);
    let decision = receiver.recv().expect("approval reply");
    assert!(decision.approved);
    assert!(app.plans[&key].approved);
    assert!(app.plans[&key].auto_continue);

    let (reply, receiver) = mpsc::channel();
    app.handle_plan_request(
        &key,
        vec![
            step("first", PlanStepStatus::Completed),
            step("second", PlanStepStatus::InProgress),
            step("模型新增的步骤", PlanStepStatus::Pending),
        ],
        reply,
    );
    let decision = receiver.recv().expect("update reply");
    assert!(decision.approved);
    assert!(
        app.pending_plans.is_empty(),
        "已批准计划只更新状态，不再次弹窗"
    );
    let plan = &app.plans[&key];
    assert_eq!(plan.steps.len(), 2, "不能通过更新追加新的列表内容");
    assert_eq!(plan.steps[0].title, "first");
    assert_eq!(plan.steps[0].status, PlanStepStatus::Completed);
    assert_eq!(plan.steps[1].status, PlanStepStatus::InProgress);
}

#[test]
fn edited_plan_is_reloaded_from_disk_and_merged_by_step_id() {
    let project = Project::new();
    let mut app = app(&project);
    let _tx = task(&mut app, &project.0, "seed");
    let key = (project.0.clone(), "seed".to_string());

    let (reply, _receiver) = mpsc::channel();
    app.handle_plan_request(
        &key,
        vec![
            step("first", PlanStepStatus::Pending),
            step("second", PlanStepStatus::Pending),
        ],
        reply,
    );
    app.resolve_plan_approval(true);
    assert_eq!(app.plans[&key].steps[0].id, "step-1");

    // 模拟用户在审批弹窗里改名、新增步骤后落盘。
    let mut plan = app.plans[&key].clone();
    plan.steps[0].title = "用户改名后的第一步".into();
    plan.steps[1].title = "用户改名后的第二步".into();
    plan.steps.push(PlanStep {
        id: "step-added".into(),
        title: "用户新增的步骤".into(),
        status: PlanStepStatus::Pending,
    });
    let path = runtime::sessions_dir(&project.0).join("seed.plan.json");
    std::fs::write(&path, serde_json::to_string_pretty(&plan).unwrap()).expect("write plan");

    // 重新打开会话应从磁盘恢复计划，而不是丢失。
    app.plans.clear();
    app.select_session("seed");
    assert_eq!(app.plans[&key].steps.len(), 3);
    assert_eq!(app.plans[&key].steps[0].title, "用户改名后的第一步");

    // 模型按 id 更新状态时，即使标题对不上也能命中用户改过的步骤。
    let ids: Vec<String> = app.plans[&key]
        .steps
        .iter()
        .map(|step| step.id.clone())
        .collect();
    let (reply, receiver) = mpsc::channel();
    app.handle_plan_request(
        &key,
        vec![
            PlanStep {
                id: ids[0].clone(),
                title: "模型侧旧标题".into(),
                status: PlanStepStatus::Completed,
            },
            PlanStep {
                id: ids[1].clone(),
                title: "模型侧旧标题".into(),
                status: PlanStepStatus::InProgress,
            },
            PlanStep {
                id: ids[2].clone(),
                title: "模型侧旧标题".into(),
                status: PlanStepStatus::Completed,
            },
        ],
        reply,
    );
    assert!(receiver.recv().expect("update reply").approved);
    let plan = &app.plans[&key];
    assert_eq!(plan.steps[0].status, PlanStepStatus::Completed);
    assert_eq!(plan.steps[0].title, "用户改名后的第一步");
    assert_eq!(plan.steps[1].status, PlanStepStatus::InProgress);
    assert_eq!(plan.steps[2].status, PlanStepStatus::Completed);
}

#[test]
fn completed_plan_is_treated_as_a_new_plan_request() {
    let project = Project::new();
    let mut app = app(&project);
    let _tx = task(&mut app, &project.0, "seed");
    let key = (project.0.clone(), "seed".to_string());
    app.plans.insert(
        key.clone(),
        SessionPlan {
            steps: vec![step("old", PlanStepStatus::Completed)],
            approved: true,
            auto_continue: false,
            continuations: 0,
        },
    );

    let (reply, receiver) = mpsc::channel();
    app.handle_plan_request(&key, vec![step("new", PlanStepStatus::Pending)], reply);
    assert_eq!(app.pending_plans.len(), 1);

    app.resolve_plan_approval(false);
    assert!(!receiver.recv().expect("rejection reply").approved);
    assert_eq!(app.plans[&key].steps[0].title, "old");
}
