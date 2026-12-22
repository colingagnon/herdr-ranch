//! The kit itself: isolation and teardown.

use herdr_testkit::TestServer;
use serde_json::json;

#[test]
fn server_starts_empty_and_outside_real_home() {
    let server = TestServer::start().unwrap();
    assert!(server.topology().unwrap().workspaces.is_empty());
    let real_home = std::env::var("HOME").unwrap();
    assert!(
        !server.socket().starts_with(&real_home),
        "test socket is under the real HOME"
    );
    server.stop().unwrap();
}

#[test]
fn servers_do_not_share_state() {
    let s1 = TestServer::start().unwrap();
    let s2 = TestServer::start().unwrap();
    s1.rpc(
        "workspace.create",
        json!({"cwd": "/tmp", "label": "only-in-s1", "focus": false}),
    )
    .unwrap();
    assert_eq!(s1.topology().unwrap().workspaces.len(), 1);
    assert!(s2.topology().unwrap().workspaces.is_empty());
}

#[test]
fn panes_do_not_inherit_the_host_session() {
    let server = TestServer::start().unwrap();
    let ws = server
        .rpc(
            "workspace.create",
            json!({"cwd": "/tmp", "label": "w", "focus": false}),
        )
        .unwrap();
    let pane = ws["root_pane"]["pane_id"].as_str().unwrap();
    let env = server.pane_env(pane).unwrap();
    assert_eq!(
        env.get("HERDR_SOCKET_PATH").map(String::as_str),
        server.socket().to_str()
    );
    assert_eq!(env.get("HOME").map(|h| h.as_str()), server.home().to_str());
}

#[test]
fn stop_removes_the_temp_home() {
    let server = TestServer::start().unwrap();
    let home = server.home().to_owned();
    assert!(home.exists());
    server.stop().unwrap();
    assert!(!home.exists());
}

#[test]
fn reports_the_server_version() {
    let server = TestServer::start().unwrap();
    let v = server.server_version().unwrap();
    eprintln!("herdr server under test: {v}");
    assert!(v.starts_with("0."), "{v}");
}
