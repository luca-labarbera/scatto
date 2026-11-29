use std::process::Command;

const RUNTIME_FAILURE_EXIT_CODE: i32 = 70;
const FOREIGN_THREAD_MESSAGE: &str = "scatto runtime: managed call from a foreign thread";
const OWNER_READY_MARKER: &str = "owner-ready";

unsafe extern "C" {
    fn scatto_rt_task_await(
        handle: i64,
        output: *mut u8,
        result_offset: usize,
        result_size: usize,
    ) -> i32;
    fn scatto_rt_task_await_into(
        child: i64,
        parent_result_offset: usize,
        result_size: usize,
    ) -> i32;
    fn scatto_rt_task_checkpoint() -> i32;
}

fn run_ignored_child(test: &str) -> std::process::Output {
    let executable = std::env::current_exe().expect("test executable path");
    Command::new(executable)
        .args(["--exact", test, "--ignored", "--nocapture"])
        .output()
        .expect("fatal child process")
}

fn assert_foreign_thread_rejected(test: &str) {
    let output = run_ignored_child(test);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(RUNTIME_FAILURE_EXIT_CODE),
        "stderr: {stderr}"
    );
    assert!(stderr.contains(FOREIGN_THREAD_MESSAGE), "stderr: {stderr}");
    assert!(stderr.contains(OWNER_READY_MARKER), "stderr: {stderr}");
}

#[test]
#[ignore = "child process test"]
fn foreign_thread_gc_child() {
    scatto_runtime::scatto_rt_gc_collect();
    eprintln!("{OWNER_READY_MARKER}");
    let _ = std::thread::spawn(|| scatto_runtime::scatto_rt_gc_collect()).join();
}

#[test]
fn foreign_thread_gc_is_rejected() {
    assert_foreign_thread_rejected("foreign_thread_gc_child");
}

#[test]
#[ignore = "child process test"]
fn foreign_thread_roots_child() {
    let mut root = scatto_runtime::RootEntry {
        address: 0,
        descriptor: 0,
    };
    // SAFETY: `root` stays live until the helper thread exits the process.
    unsafe { scatto_runtime::scatto_rt_roots_push(&mut root, 1) };
    eprintln!("{OWNER_READY_MARKER}");
    let _ = std::thread::spawn(|| scatto_runtime::scatto_rt_roots_pop()).join();
}

#[test]
fn foreign_thread_roots_are_rejected() {
    assert_foreign_thread_rejected("foreign_thread_roots_child");
}

#[test]
#[ignore = "child process test"]
fn foreign_thread_task_child() {
    scatto_runtime::scatto_rt_gc_collect();
    eprintln!("{OWNER_READY_MARKER}");
    let _ = std::thread::spawn(|| {
        // SAFETY: the zero result size does not dereference the null output,
        // and the foreign-thread check exits before handle validation.
        unsafe { scatto_rt_task_await(1, std::ptr::null_mut(), 0, 0) };
    })
    .join();
}

#[test]
fn foreign_thread_task_poll_is_rejected() {
    assert_foreign_thread_rejected("foreign_thread_task_child");
}

#[test]
#[ignore = "child process test"]
fn foreign_thread_task_await_into_child() {
    scatto_runtime::scatto_rt_gc_collect();
    eprintln!("{OWNER_READY_MARKER}");
    let _ = std::thread::spawn(|| {
        // SAFETY: the foreign-thread check exits before parent or child lookup.
        unsafe { scatto_rt_task_await_into(1, 0, 0) };
    })
    .join();
}

#[test]
fn foreign_thread_task_await_into_is_rejected() {
    assert_foreign_thread_rejected("foreign_thread_task_await_into_child");
}

#[test]
#[ignore = "child process test"]
fn foreign_thread_task_checkpoint_child() {
    scatto_runtime::scatto_rt_gc_collect();
    eprintln!("{OWNER_READY_MARKER}");
    let _ = std::thread::spawn(|| {
        // SAFETY: the foreign-thread check exits before dispatch inspection.
        unsafe { scatto_rt_task_checkpoint() };
    })
    .join();
}

#[test]
fn foreign_thread_task_checkpoint_is_rejected() {
    assert_foreign_thread_rejected("foreign_thread_task_checkpoint_child");
}
