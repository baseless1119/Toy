use super::super::control::{Accepted, Controller, Input};
use super::super::test_support::{answer, conversation, output, root, saved, users, Project};
use super::{run_batch, BatchRequest};
use std::io::{self, Write};

// Re-enter the input controller from flush: no scheduler timing or polling is
// needed to observe exactly the state exposed by a published settled notice.
struct InputAtSettlement<'a> {
    control: Controller,
    request: &'a BatchRequest,
    bytes: Vec<u8>,
    next: Option<Input>,
    fail_flush: bool,
}
impl Write for InputAtSettlement<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.bytes.ends_with(b"[settled]\n") && self.next.is_none() {
            let (session, tree) =
                runtime::load_session_state_from_path(&self.request.session_path).unwrap();
            assert_eq!(session.messages, tree.restore_session().unwrap().messages);
            assert_eq!(session.messages.len(), 2, "save must precede settlement");
            assert!(!self.control.is_busy().unwrap(), "settled must expose idle");
            let Accepted::Root(next) = self.control.accept("next".into(), None).unwrap() else {
                panic!("a settled batch cannot own the next input");
            };
            self.next = Some(next);
            if self.fail_flush {
                return Err(io::Error::other("settled flush lost"));
            }
        }
        Ok(())
    }
}

#[test]
fn settled_flush_accepts_new_root_and_old_batch_cannot_clear_its_ownership() {
    let project = Project::new();
    let request = project.request();
    let control = Controller::new();
    let first = root(&control);
    let calls = std::cell::Cell::new(0);
    let mut runtime = conversation(|request, context| {
        calls.set(calls.get() + 1);
        assert!(!context.is_cancelled());
        assert_eq!(
            users(&request),
            if calls.get() == 1 {
                vec!["root"]
            } else {
                vec!["root", "next"]
            }
        );
        Ok(answer("answer"))
    });
    let mut writer = InputAtSettlement {
        control: control.clone(),
        request: &request,
        bytes: vec![],
        next: None,
        fail_flush: false,
    };
    let report = run_batch(&mut runtime, &request, first, &control, &mut writer);
    assert!(report.fatal_error.is_none() && report.save_error.is_none());
    assert!(control.is_busy().unwrap(), "next root must remain owned");
    let next = writer.next.take().unwrap();
    assert_eq!(next.id, 2);
    assert!(!control
        .token()
        .unwrap()
        .load(std::sync::atomic::Ordering::Acquire));
    let mut bytes = writer.bytes;
    let report = run_batch(&mut runtime, &request, next, &control, &mut bytes);
    assert!(report.fatal_error.is_none() && report.save_error.is_none());
    assert!(!control.is_busy().unwrap());
    assert_eq!(calls.get(), 2);
    let text = output(bytes);
    assert_eq!(text.matches("[settled]").count(), 2);
    assert!(text.contains("[finished owner=2 incorporated=[] status=ok]"));
    saved(&runtime, &project);
}

#[test]
fn settled_flush_failure_closes_new_input_without_replaying_or_losing_saved_history() {
    let project = Project::new();
    let request = project.request();
    let control = Controller::new();
    let first = root(&control);
    let mut runtime = conversation(|_, _| Ok(answer("answer")));
    let mut writer = InputAtSettlement {
        control: control.clone(),
        request: &request,
        bytes: vec![],
        next: None,
        fail_flush: true,
    };
    let report = run_batch(&mut runtime, &request, first, &control, &mut writer);
    assert_eq!(report.fatal_error.as_deref(), Some("settled flush lost"));
    assert!(report.save_error.is_none());
    assert!(writer.next.is_some());
    assert!(control.accept("not accepted".into(), None).is_err());
    assert!(control
        .token()
        .unwrap()
        .load(std::sync::atomic::Ordering::Acquire));
    assert_eq!(runtime.session().messages.len(), 2);
    assert_eq!(output(writer.bytes).matches("[settled]").count(), 1);
    saved(&runtime, &project);
}
