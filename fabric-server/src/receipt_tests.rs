use super::*;
use fabric::canonical::ForwardRecord;

fn fixture() -> (tempfile::TempDir, Server) {
    let scratch = std::env::var_os("TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/tmp"));
    assert!(!scratch.starts_with("/tmp") && !scratch.starts_with("/dev/shm"));
    let root = tempfile::tempdir_in(scratch).unwrap();
    let credential = |name: &str| {
        let path = root.path().join(name);
        fs::write(&path, format!("canonical-test-credential-{name}")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        path
    };
    let server = Server::open(Config {
        listen: "127.0.0.1:0".into(),
        storage: root.path().join("canonical"),
        projection: root.path().join("projection"),
        quota_bytes: 4 << 20,
        projection_quota_bytes: 4 << 20,
        reader_credential_file: credential("reader"),
        nodes: ["alpha", "beta"]
            .into_iter()
            .map(|origin| NodeGrant {
                origin: origin.into(),
                credential_file: credential(origin),
            })
            .collect(),
        decision_writers: vec![],
        node_quota_bytes: Default::default(),
        engine_endpoint: None,
        engine_auth_token_file: None,
        allow_unauthenticated_loopback_engine: false,
        max_connections: 4,
    })
    .unwrap();
    (root, server)
}

fn test_grant(
    server: &Server,
    credential: &str,
    request: &Request,
) -> handshake::AuthenticatedGrant {
    let auth = handshake::HandshakeAuth {
        reader: server.auth.reader.clone(),
        nodes: server.auth.nodes.clone(),
        writers: server.auth.writers.clone(),
        writer_bindings: server.auth.writer_bindings.clone(),
        alerts: server.auth.alerts.clone(),
        issuers: server.auth.issuers.clone(),
        authority: server.reads.authority.clone(),
    };
    let secret = if credential == "reader" {
        &auth.reader
    } else {
        auth.nodes.get(credential).unwrap()
    };
    let client_nonce = canonical::random_nonce_hex().unwrap();
    let server_nonce = canonical::random_nonce_hex().unwrap();
    let bytes = serde_json::to_vec(request).unwrap();
    let proof = canonical::build_client_proof(secret, &client_nonce, &server_nonce, &bytes);
    let peer = auth
        .verify_proof(&client_nonce, &server_nonce, &proof.proof)
        .unwrap();
    peer.verify_request(&client_nonce, &server_nonce, &bytes, &proof.request_mac)
        .unwrap()
}

fn call(server: &Server, credential: &str, request: Request) -> Result<Response, String> {
    let grant = test_grant(server, credential, &request);
    handle(
        &grant,
        request,
        &server.ledger,
        &server.projection,
        &server.auth,
        &server.projection_error,
        &server.reads,
        &mut None,
    )
}

fn probe(server: &Server, request: &ProjectionReadyRequest) -> ProjectionReadiness {
    match call(
        server,
        "reader",
        Request::ProjectionReady {
            request: request.clone(),
        },
    )
    .unwrap()
    {
        Response::ProjectionReady { readiness } => readiness,
        other => panic!("unexpected probe response {other:?}"),
    }
}

#[test]
fn projector_defers_for_foreground_activity_then_catches_up_when_quiet() {
    let (_root, server) = fixture();
    let raw = r#" { "version":2,"registry":"fabrico11y/2","identity":{"producer":"projector-test","generation":"g","sequence":1},"timestamp_ns":1,"resource":"service","data":{"kind":"log","level":"info","message":"quiet catch-up"}} "#;
    assert!(matches!(
        call(
            &server,
            "alpha",
            Request::Ingest {
                origin: "alpha".into(),
                records: vec![ForwardRecord {
                    source_id: 1,
                    raw: raw.into(),
                }],
            }
        )
        .unwrap(),
        Response::Committed { through: 1, .. }
    ));
    let Response::Rows { rows } = call(
        &server,
        "alpha",
        Request::Read {
            origin: "alpha".into(),
            after: 0,
            through: 1,
            limit: 1,
        },
    )
    .unwrap() else {
        panic!("canonical readback")
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].raw, raw);

    let reads = Arc::clone(&server.reads);
    let projection = Arc::clone(&server.projection);
    let stop = server.stop_handle();
    // A foreground request announces itself before it queues for storage.
    // Hold only that ticket so this also exercises a descheduled/pre-queue
    // request without holding either canonical storage lock.
    let foreground = ForegroundActivity::begin(&reads);
    let worker = thread::spawn(move || server.serve());
    let frontier = || {
        projection
            .lock()
            .unwrap()
            .progress()
            .frontiers
            .get("alpha")
            .copied()
            .unwrap_or(0)
    };
    thread::sleep(Duration::from_millis(300));
    let held_frontier = frontier();
    drop(foreground);

    let deadline = Instant::now() + Duration::from_secs(3);
    while frontier() < 1 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    let caught_up_frontier = frontier();
    stop.store(true, Ordering::SeqCst);
    let served = worker.join().unwrap();
    assert_eq!(held_frontier, 0);
    assert_eq!(caught_up_frontier, 1);
    assert!(served.is_ok(), "server failed: {served:?}");
}

#[test]
fn rejected_operation_version_does_not_reserve_query_slot() {
    let (_root, server) = fixture();
    let request = QueryRequest {
        version: 1,
        query_id: "version-check".into(),
        authority: None,
        scope: vec!["not-granted".into()],
        snapshot: Default::default(),
        filter: Default::default(),
        operation: fabric::query::Operation::ListRuns,
        budgets: Default::default(),
        cursor: None,
    };
    let mut lease = None;
    let request = Request::QueryWithOperationVersion {
        request,
        operation_version: 2,
    };
    let grant = test_grant(&server, "reader", &request);
    let result = handle(
        &grant,
        request,
        &server.ledger,
        &server.projection,
        &server.auth,
        &server.projection_error,
        &server.reads,
        &mut lease,
    );
    assert!(matches!(result, Err(error) if error == "unsupported query operation contract"));
    assert!(lease.is_none());
    assert!(!server.reads.queries.lock().unwrap().active);
}

#[test]
fn pressure_keeps_live_query_lease_through_response_write() {
    let (_root, server) = fixture();
    let request = Request::Plan {
        request: QueryRequest {
            version: fabric::query::API_VERSION,
            query_id: "one".into(),
            authority: None,
            scope: vec!["alpha".into()],
            snapshot: Default::default(),
            filter: Default::default(),
            operation: fabric::query::Operation::Evidence,
            budgets: Default::default(),
            cursor: None,
        },
    };
    let mut wrote = false;
    respond(
        Ok((test_grant(&server, "reader", &request), request)),
        &server.ledger,
        &server.projection,
        &server.auth,
        &server.projection_error,
        &server.reads,
        |body| {
            wrote = true;
            assert!(matches!(
                serde_json::from_slice(body),
                Ok(Response::Plan { .. })
            ));
            server.reads.pressure.store(true, Ordering::Release);
            assert!(matches!(
                call(
                    &server,
                    "reader",
                    Request::Cancel {
                        query_id: "one".into()
                    }
                ),
                Ok(Response::Cancelled { .. })
            ));
            assert!(
                server
                    .reads
                    .queries
                    .lock()
                    .unwrap()
                    .cancel
                    .load(Ordering::Acquire)
            );
            assert_eq!(
                reserve(&server.reads, "two", &mut None).unwrap_err(),
                "query busy"
            );
        },
    );
    assert!(wrote);
    assert_eq!(
        reserve(&server.reads, "two", &mut None).unwrap_err(),
        "analytical work deferred by resource pressure"
    );
    server.reads.pressure.store(false, Ordering::Release);
    assert!(reserve(&server.reads, "two", &mut None).is_ok());
}

#[test]
fn socket_write_error_retains_query_lease_until_response_cleanup() {
    use std::net::{Shutdown, TcpListener, TcpStream};

    let (_root, server) = fixture();
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let _peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut socket, _) = listener.accept().unwrap();
    // A local write-half shutdown is deterministic and leaves the peer alive.
    socket.shutdown(Shutdown::Write).unwrap();
    let request = Request::Plan {
        request: QueryRequest {
            version: fabric::query::API_VERSION,
            query_id: "write-failure".into(),
            authority: None,
            scope: vec!["alpha".into()],
            snapshot: Default::default(),
            filter: Default::default(),
            operation: fabric::query::Operation::Evidence,
            budgets: Default::default(),
            cursor: None,
        },
    };
    let mut failure = None;
    respond(
        Ok((test_grant(&server, "reader", &request), request)),
        &server.ledger,
        &server.projection,
        &server.auth,
        &server.projection_error,
        &server.reads,
        |body| {
            assert!(matches!(
                serde_json::from_slice(body),
                Ok(Response::Plan { .. })
            ));
            assert_eq!(
                reserve(&server.reads, "competing", &mut None).unwrap_err(),
                "query busy"
            );
            failure = Some(
                canonical::write_frame(&mut socket, body, Instant::now() + Duration::from_secs(2))
                    .unwrap_err(),
            );
            assert_eq!(
                reserve(&server.reads, "competing", &mut None).unwrap_err(),
                "query busy"
            );
        },
    );
    assert!(failure.unwrap().starts_with("write; outcome unknown:"));
    let mut lease = None;
    assert!(reserve(&server.reads, "competing", &mut lease).is_ok());
    assert!(lease.is_some());
}

#[test]
fn slow_tcp_reader_holds_query_lease_through_cancel_and_write_timeout() {
    use rustix::{
        event::{PollFd, PollFlags, Timespec, poll},
        net::sockopt,
    };
    use std::{
        net::{TcpListener, TcpStream},
        sync::mpsc,
    };

    let (_root, server) = fixture();
    let server = Arc::new(server);
    let mut rows = Vec::new();
    for id in 1..=25u64 {
        let raw = serde_json::json!({"version":2,"registry":"fabrico11y/2",
            "identity":{"producer":"worker","generation":"generation","sequence":id},
            "timestamp_ns":id,"resource":"local",
            "data":{"kind":"log","level":"info","message":"x".repeat(30_000)}})
        .to_string();
        let result = call(
            &server,
            "alpha",
            Request::Ingest {
                origin: "alpha".into(),
                records: vec![ForwardRecord {
                    source_id: id,
                    raw: raw.clone(),
                }],
            },
        )
        .unwrap();
        assert!(matches!(result, Response::Committed { through, .. } if through == id));
        rows.push(canonical::CanonicalRow {
            canonical_id: id,
            origin: "alpha".into(),
            source_id: id,
            raw,
        });
    }
    server.projection.lock().unwrap().apply(&rows).unwrap();
    let request = Request::Query {
        request: QueryRequest {
            version: fabric::query::API_VERSION,
            query_id: "slow-reader".into(),
            authority: None,
            scope: vec!["alpha".into()],
            snapshot: Default::default(),
            filter: Default::default(),
            operation: fabric::query::Operation::Evidence,
            budgets: fabric::query::Budgets {
                output_bytes: 1024 * 1024,
                ..Default::default()
            },
            cursor: None,
        },
    };
    let grant = test_grant(&server, "reader", &request);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut socket, _) = listener.accept().unwrap();
    sockopt::set_socket_recv_buffer_size(&client, 4096).unwrap();
    sockopt::set_socket_send_buffer_size(&socket, 4096).unwrap();
    assert!(sockopt::socket_recv_buffer_size(&client).unwrap() <= 16384);
    assert!(sockopt::socket_send_buffer_size(&socket).unwrap() <= 16384);
    let observer = socket.try_clone().unwrap();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let owner = server.clone();
    let worker = thread::spawn(move || {
        let mut failure = None;
        respond(
            Ok((grant, request)),
            &owner.ledger,
            &owner.projection,
            &owner.auth,
            &owner.projection_error,
            &owner.reads,
            |body| {
                assert!(matches!(
                    serde_json::from_slice(body),
                    Ok(Response::Query { .. })
                ));
                assert!(body.len() > 512 * 1024 && body.len() <= canonical::MAX_FRAME);
                entered_tx.send(body.len()).unwrap();
                failure = Some(
                    canonical::write_frame(
                        &mut socket,
                        body,
                        Instant::now() + Duration::from_secs(2),
                    )
                    .unwrap_err(),
                );
            },
        );
        done_tx.send(failure.unwrap()).unwrap();
    });
    assert!(entered_rx.recv_timeout(Duration::from_secs(15)).unwrap() > 512 * 1024);
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        let mut fds = [PollFd::new(&observer, PollFlags::OUT)];
        let ready = poll(
            &mut fds,
            Some(&Timespec {
                tv_sec: 0,
                tv_nsec: 10_000_000,
            }),
        )
        .unwrap();
        if ready == 0 {
            break;
        }
        assert!(Instant::now() < deadline, "sender never saturated");
    }
    assert!(matches!(done_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    assert_eq!(
        reserve(&server.reads, "competing", &mut None).unwrap_err(),
        "query busy"
    );
    assert!(matches!(
        call(
            &server,
            "reader",
            Request::Cancel {
                query_id: "slow-reader".into()
            }
        )
        .unwrap(),
        Response::Cancelled { .. }
    ));
    assert_eq!(
        reserve(&server.reads, "competing", &mut None).unwrap_err(),
        "query busy"
    );
    let error = done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(
        error.starts_with("write; outcome unknown:")
            || error.starts_with("deadline; outcome unknown"),
        "{error}"
    );
    worker.join().unwrap();
    let next = Request::Query {
        request: QueryRequest {
            version: fabric::query::API_VERSION,
            query_id: "next".into(),
            authority: None,
            scope: vec!["alpha".into()],
            snapshot: Default::default(),
            filter: Default::default(),
            operation: fabric::query::Operation::Evidence,
            budgets: fabric::query::Budgets {
                rows: 1,
                ..Default::default()
            },
            cursor: None,
        },
    };
    assert!(matches!(
        call(&server, "reader", next),
        Ok(Response::Query { .. })
    ));
    drop(client);
}

#[test]
fn exact_receipt_lookup_binds_authority_role_origin_and_source() {
    let (_root, server) = fixture();
    let raw = serde_json::json!({"version":2,"registry":"fabrico11y/2", "identity":{"producer":"alpha","generation":"sample","sequence":1}, "timestamp_ns":0,"resource":"service","data":{"kind":"log","level":"info","message":"sample"}}).to_string();
    call(
        &server,
        "alpha",
        Request::Ingest {
            origin: "alpha".into(),
            records: vec![ForwardRecord {
                source_id: 1,
                raw: raw.clone(),
            }],
        },
    )
    .unwrap();
    let request = fabric::canonical::ExactReceiptRequest {
        authority: server.reads.authority.clone(),
        origin: "alpha".into(),
        source_id: 1,
        identity: observation::decode_versioned(raw.as_bytes())
            .unwrap()
            .identity()
            .clone(),
    };
    assert!(matches!(
        call(
            &server,
            "reader",
            Request::ExactReceiptLookup {
                request: request.clone()
            }
        ),
        Ok(Response::ExactReceiptFound { row: Some(_), .. })
    ));
    assert!(
        call(
            &server,
            "alpha",
            Request::ExactReceiptLookup {
                request: request.clone()
            }
        )
        .is_err()
    );
    let mut wrong = request.clone();
    wrong.authority = "other".into();
    assert!(
        call(
            &server,
            "reader",
            Request::ExactReceiptLookup { request: wrong }
        )
        .is_err()
    );
    let mut wrong = request.clone();
    wrong.origin = "not-granted".into();
    assert!(
        call(
            &server,
            "reader",
            Request::ExactReceiptLookup { request: wrong }
        )
        .is_err()
    );
    let mut wrong = request.clone();
    wrong.source_id = 2;
    assert!(
        call(
            &server,
            "reader",
            Request::ExactReceiptLookup { request: wrong }
        )
        .is_err()
    );
    let mut absent = request;
    absent.identity.sequence = 2;
    assert!(matches!(
        call(
            &server,
            "reader",
            Request::ExactReceiptLookup { request: absent }
        ),
        Ok(Response::ExactReceiptFound { row: None, .. })
    ));
}

#[test]
fn receipt_batch_keeps_independent_scoped_outcomes() {
    use canonical::{ReceiptBatchItem, ReceiptBatchRequest, ReceiptBatchStatus as Status};
    let (_root, server) = fixture();
    let raw = |sequence: u64| {
        serde_json::json!({"version":2,"registry":"fabrico11y/2","identity":{"producer":"alpha","generation":"sample","sequence":sequence},"timestamp_ns":0,"resource":"service","data":{"kind":"log","level":"info","message":"sample"}}).to_string()
    };
    let entries: Vec<_> = (1..=2)
        .map(|id| ForwardRecord {
            source_id: id,
            raw: raw(id),
        })
        .collect();
    assert!(matches!(
        call(
            &server,
            "alpha",
            Request::Ingest {
                origin: "alpha".into(),
                records: entries
            }
        ),
        Ok(Response::Committed { through: 2, .. })
    ));
    let rows = server.ledger.lock().unwrap().replay(0, 2, 8192).unwrap();
    server.projection.lock().unwrap().apply(&rows[..1]).unwrap();
    let item = |id| ReceiptBatchItem {
        source_id: id,
        identity: observation::decode_versioned(raw(id).as_bytes())
            .unwrap()
            .identity()
            .clone(),
    };
    let mut mismatch = item(1);
    mismatch.identity.producer = "other".into();
    let request = ReceiptBatchRequest {
        authority: server.reads.authority.clone(),
        origin: "alpha".into(),
        source_barrier: 3,
        timeout_ms: 1000,
        include_digest: true,
        items: vec![item(1), item(2), mismatch, item(3), item(4), item(1)],
    };
    assert!(
        call(
            &server,
            "alpha",
            Request::ReceiptBatchReady {
                request: request.clone()
            }
        )
        .is_err()
    );
    let mut denied = request.clone();
    denied.origin = "unknown".into();
    assert!(
        call(
            &server,
            "reader",
            Request::ReceiptBatchReady { request: denied }
        )
        .is_err()
    );
    let Response::ReceiptBatchReady { readiness } =
        call(&server, "reader", Request::ReceiptBatchReady { request }).unwrap()
    else {
        panic!("missing batch")
    };
    let statuses: Vec<_> = readiness.outcomes.iter().map(|x| x.status).collect();
    assert_eq!(
        statuses,
        vec![
            Status::Ready,
            Status::Pending,
            Status::Mismatch,
            Status::Missing,
            Status::Unavailable,
            Status::Ready
        ]
    );
    assert_eq!(readiness.segment_attempts, 1);
    assert_eq!(
        readiness.outcomes[0]
            .canonical_sha256
            .as_ref()
            .unwrap()
            .len(),
        64
    );
    assert_eq!(
        readiness.outcomes[0].canonical_sha256,
        readiness.outcomes[5].canonical_sha256
    );
}

#[test]
fn receipt_batch_corrupt_canonical_row_does_not_hide_ready_peer() {
    use canonical::{ReceiptBatchItem, ReceiptBatchRequest, ReceiptBatchStatus as Status};
    let (root, server) = fixture();
    let raw = |sequence: u64| {
        serde_json::json!({"version":2,"registry":"fabrico11y/2","identity":{"producer":"alpha","generation":"sample","sequence":sequence},"timestamp_ns":0,"resource":"service","data":{"kind":"log","level":"info","message":"sample"}}).to_string()
    };
    let entries: Vec<_> = (1..=2)
        .map(|id| ForwardRecord {
            source_id: id,
            raw: raw(id),
        })
        .collect();
    assert!(matches!(
        call(
            &server,
            "alpha",
            Request::Ingest {
                origin: "alpha".into(),
                records: entries
            }
        ),
        Ok(Response::Committed { through: 2, .. })
    ));
    let rows = server.ledger.lock().unwrap().replay(0, 2, 8192).unwrap();
    server.projection.lock().unwrap().apply(&rows).unwrap();
    let db = rusqlite::Connection::open(root.path().join("canonical/canonical.sqlite")).unwrap();
    db.execute(
        "UPDATE records SET raw=42 WHERE origin='alpha' AND source_id=1",
        [],
    )
    .unwrap();
    let items = (1..=2)
        .map(|id| ReceiptBatchItem {
            source_id: id,
            identity: observation::decode_versioned(raw(id).as_bytes())
                .unwrap()
                .identity()
                .clone(),
        })
        .collect();
    let request = ReceiptBatchRequest {
        authority: server.reads.authority.clone(),
        origin: "alpha".into(),
        source_barrier: 2,
        timeout_ms: 1000,
        include_digest: false,
        items,
    };
    let Response::ReceiptBatchReady { readiness } =
        call(&server, "reader", Request::ReceiptBatchReady { request }).unwrap()
    else {
        panic!("missing batch")
    };
    assert_eq!(readiness.outcomes[0].status, Status::Unavailable);
    assert_eq!(readiness.outcomes[1].status, Status::Ready);
}

#[test]
fn exact_receipt_requires_a_queryable_committed_row() {
    let (root, server) = fixture();
    let raw = |name: &str| {
        serde_json::json!({
            "version": 2, "registry": "fabrico11y/2",
            "identity": {"producer": name, "generation": "sample", "sequence": 1},
            "timestamp_ns": 0, "resource": "service",
            "data": {"kind": "log", "level": "info", "message": "sample"}
        })
        .to_string()
    };
    for origin in ["alpha", "beta"] {
        assert!(matches!(
            call(
                &server,
                origin,
                Request::Ingest {
                    origin: origin.into(),
                    records: vec![ForwardRecord {
                        source_id: 1,
                        raw: raw(origin),
                    }],
                },
            ),
            Ok(Response::Committed { through: 1, .. })
        ));
    }
    let request = ProjectionReadyRequest {
        authority: server.reads.authority.clone(),
        origin: "beta".into(),
        source_id: 1,
        identity: observation::decode_versioned(raw("beta").as_bytes())
            .unwrap()
            .identity()
            .clone(),
        timeout_ms: 1000,
        wait: false,
    };
    assert!(matches!(
        probe(&server, &request),
        ProjectionReadiness {
            status: ProjectionStatus::Pending,
            custody_frontier: Some(1),
            projection_frontier: Some(0),
            ..
        }
    ));
    let mut wait = request.clone();
    wait.timeout_ms = 50;
    wait.wait = true;
    let start = Instant::now();
    assert_eq!(probe(&server, &wait).status, ProjectionStatus::Pending);
    assert!(start.elapsed() >= Duration::from_millis(50));
    assert!(start.elapsed() < Duration::from_secs(1));

    let rows = server.ledger.lock().unwrap().replay(0, 2, 8192).unwrap();
    server.projection.lock().unwrap().apply(&rows[..1]).unwrap();
    assert_eq!(probe(&server, &request).status, ProjectionStatus::Pending);
    server.projection.lock().unwrap().apply(&rows[1..]).unwrap();
    assert!(matches!(
        probe(&server, &request),
        ProjectionReadiness {
            status: ProjectionStatus::Visible,
            reason: ProjectionReason::CommittedRow,
            custody_frontier: Some(1),
            projection_frontier: Some(1),
            ..
        }
    ));

    let mut mismatch = request.clone();
    mismatch.source_id = 2;
    assert_eq!(
        probe(&server, &mismatch).reason,
        ProjectionReason::RecordUnavailable,
    );
    mismatch.source_id = 1;
    mismatch.identity.producer = "alpha".into();
    assert_eq!(
        probe(&server, &mismatch).reason,
        ProjectionReason::IdentityMismatch,
    );
    mismatch.authority = "wrong-authority".into();
    assert!(matches!(
        probe(&server, &mismatch),
        ProjectionReadiness {
            reason: ProjectionReason::AuthorityMismatch,
            custody_frontier: None,
            projection_frontier: None,
            ..
        }
    ));
    mismatch.authority = request.authority.clone();
    mismatch.origin = "not-granted".into();
    assert_eq!(
        probe(&server, &mismatch).reason,
        ProjectionReason::UnknownOrigin,
    );
    assert!(
        call(
            &server,
            "beta",
            Request::ProjectionReady {
                request: request.clone(),
            },
        )
        .is_err()
    );

    let segment = root.path().join("projection/segment-2-0.parquet");
    assert!(segment.is_file());
    let mut bytes = fs::read(&segment).unwrap();
    bytes[16] ^= 1;
    fs::write(segment, bytes).unwrap();
    assert!(matches!(
        probe(&server, &request),
        ProjectionReadiness {
            status: ProjectionStatus::Unavailable,
            reason: ProjectionReason::ProjectionEvidenceUnavailable,
            custody_frontier: Some(1),
            projection_frontier: Some(1),
            ..
        }
    ));
}
