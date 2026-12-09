//! The Phase 1 contract: reach a host that *requires* interactive
//! authentication, prove who you are, hold a shell, resize it, and leave
//! cleanly.

mod support;

use std::sync::Arc;

use cordis_ssh::{Connection, Endpoint, Output, PrivateKey, SshError, Step, WindowSize};
use support::{BANNER, CLIENT_KEY, CLIENT_PUBLIC_KEY, ONE_TIME_CODE, PASSWORD, Policy, USER};

fn client_key() -> PrivateKey {
    PrivateKey::parse(CLIENT_KEY, None).expect("the test key reads")
}

fn endpoint() -> Endpoint {
    Endpoint::new("fake.cluster", 22)
}

async fn connect(policy: Policy) -> (Connection, Arc<std::sync::Mutex<support::Observed>>) {
    let (stream, observed) = support::start(policy);
    let connection = Connection::connect_over(
        endpoint(),
        stream,
        Arc::new(support::TrustAndRecord::new()),
        support::client_config(),
    )
    .await
    .expect("handshake");
    (connection, observed)
}

/// The whole point of Phase 1, in one test.
#[tokio::test]
async fn logs_in_interactively_holds_a_shell_resizes_it_and_disconnects() {
    let (connection, observed) = connect(Policy { two_factor: true, ..Policy::default() }).await;

    // The server refuses passwords, so a password-only client stops here.
    let connection = match connection.password(USER, PASSWORD).await.expect("attempt") {
        Step::Rejected { remaining, retry } => {
            assert!(
                remaining.iter().any(|m| m.to_string() == "keyboard-interactive"),
                "server should have pointed us at keyboard-interactive, said {remaining:?}"
            );
            retry
        }
        other => panic!("password should have been refused, got {other:?}"),
    };

    // Two rounds, the second of which the server only asks for after the
    // first is accepted.
    let prompter = support::ScriptedPrompter::new([
        vec![PASSWORD.to_string()],
        vec![ONE_TIME_CODE.to_string()],
    ]);
    let session = match connection.interactive(USER, &prompter).await.expect("exchange") {
        Step::Authenticated(session) => session,
        other => panic!("interactive auth should have succeeded, got {other:?}"),
    };

    // The server's own wording reached us unparsed, echo flags intact.
    let asked = prompter.seen.lock().unwrap().clone();
    assert_eq!(asked.len(), 2, "server drove two rounds");
    assert_eq!(asked[0].name, "Cluster login");
    assert_eq!(asked[0].prompts[0].text, "Password: ");
    assert!(!asked[0].prompts[0].echo, "a password must not echo");
    assert!(asked[1].prompts[0].echo, "this server echoes its code prompt");

    // A shell, with a pty the far side actually received.
    let mut shell = session
        .shell(
            "xterm-256color",
            &[("TERM_PROGRAM".into(), "probe".into())],
            WindowSize::new(120, 40).pixels([1080, 720]),
            None,
        )
        .await
        .expect("a shell, though the server refused the variable");

    assert_eq!(observed.lock().unwrap().pty_term.as_deref(), Some("xterm-256color"));
    assert_eq!(observed.lock().unwrap().pty_size, Some((120, 40)));

    assert_eq!(observed.lock().unwrap().pty_pixels, Some((1080, 720)));
    assert_eq!(
        observed.lock().unwrap().environment,
        vec![("TERM_PROGRAM".to_owned(), "probe".to_owned())]
    );

    assert_eq!(read_text(&mut shell).await, BANNER);

    shell.write("echo hello\n".as_bytes().to_vec()).await.expect("write");
    assert_eq!(read_text(&mut shell).await, "echo hello\n");

    // Resize, and observe it from both ends.
    shell.resize(WindowSize::new(80, 24).pixels([720, 432])).await.expect("resize");
    assert_eq!(read_text(&mut shell).await, "resized 80x24\r\n");
    assert_eq!(observed.lock().unwrap().resizes, vec![(80, 24)]);
    assert_eq!(observed.lock().unwrap().resize_pixels, vec![(720, 432)]);
    assert_eq!(shell.size(), WindowSize::new(80, 24).pixels([720, 432]));

    shell.close().await.expect("close");
    session.disconnect().await.expect("disconnect");
}

/// Abandoning a prompt is a decision, not a wrong password. Telling someone
/// their credentials failed when they simply closed a dialog is a lie the
/// error model has to prevent.
#[tokio::test]
async fn declining_is_not_an_authentication_failure() {
    let (connection, _) = connect(Policy { two_factor: true, ..Policy::default() }).await;
    let prompter = support::ScriptedPrompter::new([]);

    match connection.interactive(USER, &prompter).await {
        Err(SshError::Declined) => {}
        other => panic!("expected Declined, got {other:?}"),
    }
}

/// A message with no prompts is not a question, and answering it with
/// nothing is not declining.
///
/// PAM text — "your password expires in 3 days", the line a cluster prints
/// once a code is accepted — reaches a client as an info request with no
/// fields, and RFC 4256 still wants a reply to it. Reading that reply as a
/// decline failed the login at the very last step, after the person had
/// already typed their code.
#[tokio::test]
async fn a_message_with_no_prompts_is_answered_without_asking_anyone() {
    let (connection, _) =
        connect(Policy { two_factor: true, announces_before_accepting: true, ..Policy::default() })
            .await;

    let prompter = support::ScriptedPrompter::new([
        vec![PASSWORD.to_string()],
        vec![ONE_TIME_CODE.to_string()],
    ]);

    match connection.interactive(USER, &prompter).await.expect("exchange") {
        Step::Authenticated(session) => session.disconnect().await.expect("disconnect"),
        other => panic!("an announcement must not fail the login, got {other:?}"),
    }

    let asked = prompter.seen.lock().unwrap().clone();
    assert_eq!(asked.len(), 2, "nobody is asked about a message with nothing to answer");
}

/// A refused host key is not an authentication failure either, and must not
/// be reported as one: the remedy is checking a fingerprint, not retyping a
/// password.
#[tokio::test]
async fn an_untrusted_host_is_refused_before_any_credential() {
    let (stream, observed) = support::start(Policy::default());

    match Connection::connect_over(
        endpoint(),
        stream,
        Arc::new(cordis_ssh::RejectAll),
        support::client_config(),
    )
    .await
    {
        Err(SshError::HostRejected { endpoint }) => assert_eq!(endpoint, "fake.cluster:22"),
        other => panic!("expected HostRejected, got {:?}", other.map(|_| "connected")),
    }

    assert_eq!(
        observed.lock().unwrap().password_attempts,
        0,
        "nothing may be offered to a host we refused"
    );
}

/// The verifier sees a fingerprint in the form a person can compare against
/// what their administrator published.
#[tokio::test]
async fn the_verifier_is_shown_a_recognisable_fingerprint() {
    let (stream, _) = support::start(Policy::default());
    let verifier = Arc::new(support::TrustAndRecord::new());

    let connection =
        Connection::connect_over(endpoint(), stream, verifier.clone(), support::client_config())
            .await
            .expect("handshake");

    let seen = verifier.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].algorithm, "ssh-ed25519");
    assert_eq!(seen[0].fingerprint, support::HOST_FINGERPRINT);
    assert!(String::from_utf8_lossy(&seen[0].encoded).starts_with("ssh-ed25519 "));

    drop(connection);
}

async fn read_text(shell: &mut cordis_ssh::Shell) -> String {
    match shell.next_output().await {
        Some(Output::Stdout(bytes)) => String::from_utf8_lossy(&bytes).into_owned(),
        other => panic!("expected stdout, got {other:?}"),
    }
}

#[tokio::test]
async fn command_channels_are_independent_of_shell_lifetime() {
    let (connection, _) = connect(Policy::default()).await;
    let prompter = support::ScriptedPrompter::new([vec![PASSWORD.to_string()]]);
    let session = match connection.interactive(USER, &prompter).await.unwrap() {
        Step::Authenticated(session) => session,
        other => panic!("unexpected authentication: {other:?}"),
    };
    let mut shell =
        session.shell("xterm-256color", &[], WindowSize::default(), None).await.unwrap();
    assert_eq!(read_text(&mut shell).await, BANNER);
    let mut command = session.exec("fixture command").await.unwrap();
    assert_eq!(read_text(&mut command).await, "fixture command");
    shell.write(b"still alive".to_vec()).await.unwrap();
    assert_eq!(read_text(&mut shell).await, "still alive");
    shell.close().await.unwrap();
    let mut next = session.exec("after shell closed").await.unwrap();
    assert_eq!(read_text(&mut next).await, "after shell closed");
}

/// A command channel asks for the session's environment, as the shell did:
/// a `tmux list-sessions` run without the shell's `LANG` prints a name it
/// cannot encode as underscores.
#[tokio::test]
async fn a_command_asks_for_the_sessions_environment() {
    let (connection, observed) = connect(Policy::default()).await;
    let prompter = support::ScriptedPrompter::new([vec![PASSWORD.to_string()]]);
    let session = match connection.interactive(USER, &prompter).await.unwrap() {
        Step::Authenticated(session) => session,
        other => panic!("unexpected authentication: {other:?}"),
    };
    let session = session.environment(vec![("LANG".into(), "zh_CN.UTF-8".into())]);
    let mut command = session.exec("tmux list-sessions").await.expect("refused LANG is no failure");
    assert_eq!(read_text(&mut command).await, "tmux list-sessions");
    assert_eq!(
        observed.lock().unwrap().environment,
        vec![("LANG".to_owned(), "zh_CN.UTF-8".to_owned())]
    );
}

/// A terminal given a command runs it in the shell's place, on a pty the
/// far side received — `ssh -t host command`.
#[tokio::test]
async fn a_terminal_can_run_a_command_instead_of_the_shell() {
    let (connection, observed) = connect(Policy::default()).await;
    let prompter = support::ScriptedPrompter::new([vec![PASSWORD.to_string()]]);
    let session = match connection.interactive(USER, &prompter).await.unwrap() {
        Step::Authenticated(session) => session,
        other => panic!("unexpected authentication: {other:?}"),
    };
    let size = WindowSize::new(90, 30);
    let mut terminal =
        session.shell("xterm-256color", &[], size, Some("htop")).await.expect("a terminal");
    assert_eq!(read_text(&mut terminal).await, "htop", "the command, not the shell's banner");
    assert_eq!(observed.lock().unwrap().pty_size, Some((90, 30)));
}

/// A subsystem is a channel the server runs a named program on — `sftp` is
/// the one files need. It carries bytes both ways, and a name the server
/// does not offer is refused rather than silently opened as nothing.
#[tokio::test]
async fn a_subsystem_opens_on_the_authenticated_session() {
    let (connection, _) = connect(Policy::default()).await;
    let prompter = support::ScriptedPrompter::new([vec![PASSWORD.to_string()]]);
    let session = match connection.interactive(USER, &prompter).await.unwrap() {
        Step::Authenticated(session) => session,
        other => panic!("unexpected authentication: {other:?}"),
    };

    let mut sftp = session.subsystem("sftp").await.unwrap();
    sftp.write(b"\x00\x00\x00\x05\x01\x00\x00\x00\x03".to_vec()).await.unwrap();
    assert_eq!(read_text(&mut sftp).await, "\x00\x00\x00\x05\x01\x00\x00\x00\x03");

    assert!(matches!(session.subsystem("no-such-thing").await, Err(SshError::ShellRefused { .. })));
}

fn locked_key() -> PrivateKey {
    PrivateKey::parse(support::LOCKED_KEY, None).expect("the locked test key reads")
}

/// A locked key is unlocked the way OpenSSH unlocks one: the server hears
/// the public half first, and the person is asked once the server said yes.
#[tokio::test]
async fn a_locked_key_is_unlocked_once_the_server_would_take_it() {
    let (connection, _) =
        connect(Policy { accepts_key: Some(support::LOCKED_PUBLIC_KEY), ..Policy::default() })
            .await;
    let unlocker = support::ScriptedUnlocker::new([Some(support::LOCKED_PASSPHRASE)]);

    match connection.private_key(USER, &locked_key(), Some(&unlocker)).await.expect("attempt") {
        Step::Authenticated(session) => session.disconnect().await.expect("disconnect"),
        other => panic!("the unlocked key should have been accepted, got {other:?}"),
    }

    let asked = unlocker.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1, "asked once");
    assert_eq!(asked[0].1, 1, "attempts count from one");
    assert_eq!(
        asked[0].0.fingerprint.as_deref(),
        Some("SHA256:geKjwKwJQtGRfWN+mIqt0nKBY/0SsaLfiVYpvHUCKKc"),
        "the person is shown which key"
    );
}

/// The prompt people learn to dismiss is the one for a key the server was
/// never going to take. A refused public half asks nobody anything, and the
/// connection is still there for the next credential.
#[tokio::test]
async fn a_locked_key_the_server_refuses_asks_nobody() {
    let (connection, observed) =
        connect(Policy { accepts_key: Some(CLIENT_PUBLIC_KEY), ..Policy::default() }).await;
    let unlocker = support::ScriptedUnlocker::new([Some(support::LOCKED_PASSPHRASE)]);

    let retry = match connection.private_key(USER, &locked_key(), Some(&unlocker)).await {
        Ok(Step::Rejected { retry, .. }) => retry,
        other => panic!("the key should have been refused, got {other:?}"),
    };
    assert!(unlocker.asked.lock().unwrap().is_empty(), "nobody was asked for a passphrase");
    assert_eq!(observed.lock().unwrap().public_key_offers, 1, "the server was asked");
    assert_eq!(observed.lock().unwrap().public_key_attempts, 0, "and nothing was signed");

    match retry.private_key(USER, &client_key(), None).await.expect("next credential") {
        Step::Authenticated(session) => session.disconnect().await.expect("disconnect"),
        other => panic!("the connection should have survived, got {other:?}"),
    }
}

async fn login(connection: Connection) -> cordis_ssh::Session {
    let prompter = support::ScriptedPrompter::new([vec![PASSWORD.to_string()]]);
    match connection.interactive(USER, &prompter).await.expect("login") {
        Step::Authenticated(session) => session,
        other => panic!("expected authentication, got {other:?}"),
    }
}

async fn handshake(stream: tokio::io::DuplexStream, host: &str) -> Connection {
    Connection::connect_over(
        Endpoint::new(host, 22),
        stream,
        Arc::new(support::TrustAndRecord::new()),
        support::client_config(),
    )
    .await
    .expect("handshake")
}

/// `ProxyJump`: the destination's handshake runs on a channel the jump
/// opened, and the shell that comes back is the destination's. The jump is
/// authenticated on its own and never sees a shell.
#[tokio::test]
async fn a_jump_forwards_the_next_handshake_to_the_destination() {
    let (destination, destination_seen) = support::start(Policy::default());
    let (jump_stream, jump_seen) = support::start_forwarding(Policy::default(), destination);

    let jump = login(handshake(jump_stream, "bastion.example").await).await;
    let connection = Connection::connect_through(
        jump,
        Endpoint::new("lab.example", 22),
        Arc::new(support::TrustAndRecord::new()),
        support::client_config(),
    )
    .await
    .expect("forwarded handshake");

    let session = login(connection).await;
    let mut shell =
        session.shell("xterm-256color", &[], WindowSize::default(), None).await.expect("shell");
    assert_eq!(read_text(&mut shell).await, BANNER);
    assert!(jump_seen.lock().unwrap().pty_term.is_none(), "the jump must not have opened a shell");
    assert_eq!(destination_seen.lock().unwrap().pty_term.as_deref(), Some("xterm-256color"));
}

/// A server that does not forward is a refused channel, not a rejected
/// password. The two want different words in front of a person.
#[tokio::test]
async fn a_jump_that_will_not_forward_says_so() {
    let (jump_stream, _) = support::start(Policy::default());
    let jump = login(handshake(jump_stream, "bastion.example").await).await;

    match Connection::connect_through(
        jump,
        Endpoint::new("lab.example", 22),
        Arc::new(support::TrustAndRecord::new()),
        support::client_config(),
    )
    .await
    {
        Err(SshError::Unreachable { endpoint, cause }) => {
            assert!(endpoint.contains("lab.example"), "{endpoint}");
            assert!(cause.contains("refused to forward"), "{cause}");
        }
        other => panic!("expected a refused forward, got {other:?}"),
    }
}
