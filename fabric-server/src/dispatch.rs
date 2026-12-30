//! Authenticated request dispatch, receipt readiness, and query preparation.

use crate::{
    Auth, QueryGuard, ReadState, canonical_state, handshake, ledger::Ledger, reserve,
    segment_ticket,
};
use fabric::{
    canonical::{
        self, ProjectionReadiness, ProjectionReadyRequest, ProjectionReason, ProjectionStatus,
        Request, Response,
    },
    observation,
    query::QueryRequest,
};
use fabric_query::Projection;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, TryLockError, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};

pub(crate) fn receipt_readiness(
    request: &ProjectionReadyRequest,
    reads: &ReadState,
    projection: &Mutex<Projection>,
    projection_error: &Mutex<Option<String>>,
    query_lease: &mut Option<QueryGuard>,
) -> ProjectionReadiness {
    let deadline = Instant::now() + Duration::from_millis(request.timeout_ms.into());
    let mut report = ProjectionReadiness {
        status: ProjectionStatus::Unavailable,
        authority: None,
        reason: ProjectionReason::AuthorityMismatch,
        custody_frontier: None,
        projection_frontier: None,
    };
    if request.authority != reads.authority {
        return report;
    }
    report.authority = Some(reads.authority.clone());
    let Ok(frontiers) = reads.frontiers.try_read() else {
        report.reason = ProjectionReason::CustodyEvidenceUnavailable;
        return report;
    };
    let custody = frontiers.get(&request.origin).copied().unwrap_or(0);
    report.custody_frontier = Some(custody);
    drop(frontiers);
    if reads.engine.is_some() {
        // Native custody has no independently committed Parquet witness.
        report.reason = ProjectionReason::BackendUnsupported;
        return report;
    }
    if let Ok(current) = projection.try_lock() {
        report.projection_frontier = current.source_frontier(&request.origin).ok();
    }
    if request.source_id > custody {
        report.reason = ProjectionReason::RecordUnavailable;
        return report;
    }
    report.reason = ProjectionReason::ProjectionEvidenceUnavailable;
    let Ok(cancel) = reserve(reads, "projection-ready", query_lease) else {
        return report;
    };
    let row = {
        let Ok(reader) = reads.reader.try_lock() else {
            report.reason = ProjectionReason::CustodyEvidenceUnavailable;
            return report;
        };
        let Ok(rows) = reader.read(&request.origin, request.source_id - 1, request.source_id, 1)
        else {
            report.reason = ProjectionReason::CustodyEvidenceUnavailable;
            return report;
        };
        let Some(row) = rows.into_iter().next() else {
            report.reason = ProjectionReason::RecordUnavailable;
            return report;
        };
        row
    };
    let Ok(observation) = observation::decode_versioned(row.raw.as_bytes()) else {
        report.reason = ProjectionReason::CustodyEvidenceUnavailable;
        return report;
    };
    if row.origin != request.origin
        || row.source_id != request.source_id
        || observation.identity() != &request.identity
    {
        report.reason = ProjectionReason::IdentityMismatch;
        return report;
    }
    while Instant::now() < deadline {
        if cancel.load(Ordering::Acquire)
            || !matches!(projection_error.try_lock(), Ok(error) if error.is_none())
        {
            report.status = ProjectionStatus::Unavailable;
            report.reason = ProjectionReason::ProjectionEvidenceUnavailable;
            return report;
        }
        match projection.try_lock() {
            Ok(projected) => {
                let Ok(frontier) = projected.source_frontier(&request.origin) else {
                    report.status = ProjectionStatus::Unavailable;
                    report.reason = ProjectionReason::ProjectionEvidenceUnavailable;
                    return report;
                };
                report.projection_frontier = Some(frontier);
                if frontier >= request.source_id {
                    report.status = ProjectionStatus::Unavailable;
                    report.reason = ProjectionReason::ProjectionEvidenceUnavailable;
                    match projected.proves_projected_row(&row, &cancel, deadline) {
                        Ok(true) => {
                            report.status = ProjectionStatus::Visible;
                            report.reason = ProjectionReason::CommittedRow;
                        }
                        Ok(false) => report.reason = ProjectionReason::ProjectedRowUnavailable,
                        Err(_) => {}
                    }
                    return report;
                }
                report.status = ProjectionStatus::Pending;
                report.reason = ProjectionReason::AwaitingProjection;
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Poisoned(_)) => {
                report.status = ProjectionStatus::Unavailable;
                report.reason = ProjectionReason::ProjectionEvidenceUnavailable;
                return report;
            }
        }
        if !request.wait {
            break;
        }
        thread::sleep(
            Duration::from_millis(10).min(deadline.saturating_duration_since(Instant::now())),
        );
    }
    report
}

pub(crate) fn receipt_batch_readiness(
    request: &canonical::ReceiptBatchRequest,
    reads: &ReadState,
    projection: &Mutex<Projection>,
    projection_error: &Mutex<Option<String>>,
    query_lease: &mut Option<QueryGuard>,
) -> canonical::ReceiptBatchReadiness {
    use canonical::{
        ReceiptBatchOutcome as Outcome, ReceiptBatchReadiness as Report,
        ReceiptBatchStatus as Status,
    };
    let deadline = Instant::now() + Duration::from_millis(request.timeout_ms.into());
    let mut report = Report {
        authority: request.authority.clone(),
        origin: request.origin.clone(),
        source_barrier: request.source_barrier,
        custody_frontier: None,
        projection_frontier: None,
        outcomes: request
            .items
            .iter()
            .cloned()
            .map(|item| Outcome {
                item,
                status: Status::Unavailable,
                reason: ProjectionReason::CustodyEvidenceUnavailable,
                canonical_sha256: None,
            })
            .collect(),
        segment_attempts: 0,
        segment_bytes_reserved: 0,
        segment_rows_reserved: 0,
    };
    if request.authority != reads.authority {
        for outcome in &mut report.outcomes {
            outcome.reason = ProjectionReason::AuthorityMismatch;
        }
        return report;
    }
    let Ok(frontiers) = reads.frontiers.try_read() else {
        return report;
    };
    let custody = frontiers.get(&request.origin).copied().unwrap_or(0);
    report.custody_frontier = Some(custody);
    drop(frontiers);
    if reads.engine.is_some() {
        for outcome in &mut report.outcomes {
            outcome.reason = ProjectionReason::BackendUnsupported;
        }
        return report;
    }
    for outcome in &mut report.outcomes {
        if outcome.item.source_id > request.source_barrier {
            outcome.reason = ProjectionReason::RecordUnavailable;
        } else if outcome.item.source_id > custody {
            outcome.status = Status::Missing;
            outcome.reason = ProjectionReason::RecordUnavailable;
        }
    }
    let Ok(cancel) = reserve(reads, "receipt-batch-ready", query_lease) else {
        return report;
    };
    let ids: Vec<u64> = request
        .items
        .iter()
        .filter(|item| item.source_id <= request.source_barrier && item.source_id <= custody)
        .map(|item| item.source_id)
        .collect();
    let rows = match reads.reader.try_lock() {
        Ok(reader) => reader.batch_read(&request.origin, &ids, deadline),
        Err(_) => return report,
    };
    let Ok(rows) = rows else {
        return report;
    };
    let mut verified = Vec::new();
    for (index, outcome) in report.outcomes.iter_mut().enumerate() {
        let id = outcome.item.source_id;
        if id > request.source_barrier || id > custody {
            continue;
        }
        let Some(row) = rows.get(&id) else {
            continue;
        };
        let row = match row {
            Ok(Some(row)) => row,
            Ok(None) => {
                outcome.status = Status::Missing;
                outcome.reason = ProjectionReason::RecordUnavailable;
                continue;
            }
            Err(()) => continue,
        };
        let Ok(observation) = observation::decode_versioned(row.raw.as_bytes()) else {
            continue;
        };
        if row.origin != request.origin
            || row.source_id != id
            || observation.identity() != &outcome.item.identity
        {
            outcome.status = Status::Mismatch;
            outcome.reason = ProjectionReason::IdentityMismatch;
            continue;
        }
        outcome.reason = ProjectionReason::ProjectionEvidenceUnavailable;
        verified.push((index, row.clone()));
    }
    let Ok(projected) = projection.try_lock() else {
        return report;
    };
    let Ok(frontier) = projected.source_frontier(&request.origin) else {
        return report;
    };
    report.projection_frontier = Some(frontier);
    let mut candidates = Vec::new();
    let mut indexes = Vec::new();
    for (index, row) in verified {
        let outcome = &mut report.outcomes[index];
        if !matches!(projection_error.try_lock(),Ok(error) if error.is_none())
            || Instant::now() >= deadline
        {
            continue;
        }
        if outcome.item.source_id > frontier {
            outcome.status = Status::Pending;
            outcome.reason = ProjectionReason::AwaitingProjection;
            continue;
        }
        indexes.push(index);
        candidates.push(row);
    }
    let (results, segments, bytes, rows_scanned) =
        projected.proves_projected_rows(&candidates, &cancel, deadline);
    report.segment_attempts = segments;
    report.segment_bytes_reserved = bytes;
    report.segment_rows_reserved = rows_scanned;
    for ((index, row), result) in indexes.into_iter().zip(candidates).zip(results) {
        let outcome = &mut report.outcomes[index];
        match result {
            Ok(true) => {
                outcome.status = Status::Ready;
                outcome.reason = ProjectionReason::CommittedRow;
                if request.include_digest {
                    outcome.canonical_sha256 = Some(
                        Sha256::digest(row.raw.as_bytes())
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect(),
                    );
                }
            }
            Ok(false) => {
                outcome.reason = ProjectionReason::ProjectedRowUnavailable;
            }
            Err(_) => {
                outcome.reason = ProjectionReason::ProjectionEvidenceUnavailable;
            }
        }
    }
    report
}

pub(crate) fn respond(
    request: Result<(handshake::AuthenticatedGrant, Request), String>,
    ledger: &Arc<Mutex<Ledger>>,
    projection: &Arc<Mutex<Projection>>,
    auth: &Auth,
    projection_error: &Mutex<Option<String>>,
    reads: &ReadState,
    write: impl FnOnce(&[u8]),
) {
    // The query lease covers execution, encoding, the write attempt and response cleanup.
    let mut query_lease = None;
    let response = request
        .and_then(|(grant, req)| {
            handle(
                &grant,
                req,
                ledger,
                projection,
                auth,
                projection_error,
                reads,
                &mut query_lease,
            )
        })
        .unwrap_or_else(|error| Response::Error { error });
    let body = serde_json::to_vec(&response).and_then(|body| {
        if body.len() <= canonical::MAX_FRAME {
            Ok(body)
        } else {
            serde_json::to_vec(&Response::Error {
                error: "response byte limit".into(),
            })
        }
    });
    if let Ok(body) = body {
        write(&body);
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn handle(
    grant: &handshake::AuthenticatedGrant,
    request: Request,
    ledger: &Arc<Mutex<Ledger>>,
    projection: &Arc<Mutex<Projection>>,
    auth: &Auth,
    projection_error: &Mutex<Option<String>>,
    reads: &ReadState,
    query_lease: &mut Option<QueryGuard>,
) -> Result<Response, String> {
    if grant.authority() != reads.authority {
        return Err("unauthorized".into());
    }
    let reader = grant.is_reader();
    let node = grant.node();
    let writer = grant.writer();
    let alert = grant.alert();
    if alert.is_some()
        && !matches!(
            &request,
            Request::AlertInboxPage { .. }
                | Request::AlertInboxResume { .. }
                | Request::AlertInboxPageBound { .. }
                | Request::AlertInboxResumeBound { .. }
        )
    {
        return Err("alert credential required for inbox only".into());
    }
    let issuer = grant.issuer();
    if issuer.is_some()
        && !matches!(
            &request,
            Request::IssueEvidenceRecord { .. } | Request::ReadIssuedEvidenceRecord { .. }
        )
    {
        return Err("issuer credential cannot perform this operation".into());
    }
    if writer.is_some()
        && !matches!(
            &request,
            Request::AcceptPlan { .. }
                | Request::PlanPage { .. }
                | Request::RevokePlanCursors { .. }
                | Request::SubscribePlan { .. }
                | Request::PollPlanHint { .. }
        )
    {
        return Err("decision writer cannot read or ingest".into());
    }
    // Normalize the additive command only after authentication and reader
    // authorization, and before telemetry, preparation or analytical admission.
    let request = match request {
        Request::QueryWithOperationVersion {
            request,
            operation_version,
        } => {
            if !reader {
                return Err("read credential required".into());
            }
            let request = fabric::query::contracts::negotiate_v1(request, operation_version)
                .map_err(|_| "unsupported query operation contract")?
                .into_request();
            Request::Query { request }
        }
        request => request,
    };
    let allows = |origin: &str| reader && auth.nodes.contains_key(origin) || node == Some(origin);

    let mut measurement = reads
        .telemetry
        .as_ref()
        .and_then(|telemetry| telemetry.measure(&request, node, reader, auth));
    match request {
        Request::AlertInboxPage {
            version,
            limit,
            cursor,
        } => {
            let (principal, provision) = alert.ok_or("alert credential required")?;
            reads
                .alert_inbox
                .as_ref()
                .ok_or("alert inbox disabled")?
                .page(
                    grant.authority(),
                    principal,
                    provision,
                    version,
                    limit,
                    cursor,
                )
        }
        Request::AlertInboxResume {
            version,
            limit,
            checkpoint,
        } => {
            let (principal, provision) = alert.ok_or("alert credential required")?;
            reads
                .alert_inbox
                .as_ref()
                .ok_or("alert inbox disabled")?
                .resume(
                    grant.authority(),
                    principal,
                    provision,
                    version,
                    limit,
                    checkpoint,
                )
        }
        Request::AlertInboxPageBound { limit } => {
            let (principal, provision) = alert.ok_or("alert credential required")?;
            reads
                .alert_inbox
                .as_ref()
                .ok_or("alert inbox disabled")?
                .bound_page(grant.authority(), principal, provision, limit, None)
        }
        Request::AlertInboxResumeBound { limit, checkpoint } => {
            let (principal, provision) = alert.ok_or("alert credential required")?;
            reads
                .alert_inbox
                .as_ref()
                .ok_or("alert inbox disabled")?
                .bound_page(
                    grant.authority(),
                    principal,
                    provision,
                    limit,
                    Some(checkpoint),
                )
        }
        Request::IssueEvidenceRecord { request } => {
            let issuer = issuer.ok_or("issuer credential required")?;
            let receipt =
                canonical_state(ledger, reads)?.issue_evidence_record(issuer, &request)?;
            Ok(Response::EvidenceRecordIssued { receipt })
        }
        Request::ReadIssuedEvidenceRecord { request } => {
            let issuer = issuer.ok_or("issuer credential required")?;
            let readback = canonical_state(ledger, reads)?.read_issued_record(issuer, &request)?;
            Ok(Response::IssuedEvidenceRecord { readback })
        }
        Request::AcceptPlan { body } => {
            let writer = writer.ok_or("decision writer credential required")?;
            observation::check_json_depth(
                body.as_bytes(),
                canonical::MAX_ACCEPT_BODY,
                observation::MAX_DEPTH + 2,
            )?;
            let command: canonical::AcceptPlan =
                serde_json::from_str(&body).map_err(|_| "invalid acceptance command")?;
            if command.scope.0 != writer.scope || command.origin != writer.origin {
                return Err("unauthorized plan scope".into());
            }
            let mut state = canonical_state(ledger, reads)?;
            let result = state.accept_plan(writer, &body)?;
            if let Ok(mut hints) = reads.plan_hints.lock() {
                hints.signal(&command.scope.0);
            }
            drop(state); // Hold canonical admission through the advisory signal.
            Ok(Response::PlanAccepted { decision: result })
        }
        Request::PlanPage { request } => {
            let writer = writer.ok_or("decision writer credential required")?;
            match canonical_state(ledger, reads)?.plan_page(writer, &request)? {
                Ok(page) => Ok(Response::PlanPage { page }),
                Err(reason) => Ok(Response::PlanCursorFailure { reason }),
            }
        }
        Request::RevokePlanCursors { scope } => {
            let writer = writer.ok_or("decision writer credential required")?;
            let mut state = canonical_state(ledger, reads)?;
            state.revoke_plan_cursors(writer, &scope.0)?;
            if let Ok(mut hints) = reads.plan_hints.lock() {
                hints.revoke(&scope.0);
            }
            Ok(Response::PlanCursorsRevoked)
        }
        Request::SubscribePlan { scope } => {
            let writer = writer.ok_or("decision writer credential required")?;
            let state = canonical_state(ledger, reads)?;
            let (epoch, frontier) = state.plan_cursor_identity(writer, &scope.0)?;
            let mut hints = reads.plan_hints.lock().map_err(|_| "hint lock")?;
            let subscription = hints.subscribe(&writer.writer, &scope.0, epoch)?;
            drop(hints);
            // Registration and the captured frontier share the canonical lock with commit/signal.
            drop(state);
            match subscription {
                Some(subscription) => Ok(Response::PlanSubscribed {
                    subscription,
                    frontier,
                }),
                None => Ok(Response::PlanCursorFailure {
                    reason: canonical::PlanCursorFailure::Capacity,
                }),
            }
        }
        Request::PollPlanHint {
            scope,
            subscription,
        } => {
            let writer = writer.ok_or("decision writer credential required")?;
            let state = canonical_state(ledger, reads)?;
            let (epoch, _) = state.plan_cursor_identity(writer, &scope.0)?;
            let mut hints = reads.plan_hints.lock().map_err(|_| "hint lock")?;
            match hints.poll(&writer.writer, &scope.0, epoch, &subscription) {
                Ok(pending) => Ok(Response::PlanHint { pending }),
                Err(reason) => Ok(Response::PlanCursorFailure { reason }),
            }
        }
        Request::Ingest { origin, records } => {
            if node != Some(origin.as_str()) {
                return Err("unauthorized origin".into());
            }
            let mut ledger = canonical_state(ledger, reads)?;
            let result = ledger.ingest(&origin, &records);
            *reads
                .frontiers
                .write()
                .map_err(|_| "canonical catalog lock")? = ledger.frontiers()?;
            let through = result?;
            if let Some(observation) = &mut measurement {
                observation.succeed();
            }
            Ok(Response::Committed {
                authority: ledger.authority.clone(),
                origin,
                through,
            })
        }
        Request::Read {
            origin,
            after,
            through,
            limit,
        } => {
            if !allows(&origin) {
                return Err("unauthorized origin".into());
            }
            Ok(Response::Rows {
                rows: if reads.engine.is_some() {
                    reads
                        .reader
                        .lock()
                        .map_err(|_| "canonical read lock")?
                        .read(&origin, after, through, limit)?
                } else {
                    canonical_state(ledger, reads)?.read(&origin, after, through, limit)?
                },
            })
        }
        Request::Lookup { origin, identity } => {
            if !allows(&origin) {
                return Err("unauthorized origin".into());
            }
            Ok(Response::Found {
                row: if reads.engine.is_some() {
                    reads
                        .reader
                        .lock()
                        .map_err(|_| "canonical read lock")?
                        .lookup(&origin, &identity)?
                } else {
                    canonical_state(ledger, reads)?.lookup(&origin, &identity)?
                },
            })
        }
        Request::ExactReceiptLookup { request } => {
            if !reader {
                return Err("read credential required".into());
            }
            request.validate()?;
            if request.authority != reads.authority || !allows(&request.origin) {
                return Err("canonical authority or origin mismatch".into());
            }
            let row = if reads.engine.is_some() {
                reads
                    .reader
                    .lock()
                    .map_err(|_| "canonical read lock")?
                    .lookup(&request.origin, &request.identity)?
            } else {
                canonical_state(ledger, reads)?.lookup(&request.origin, &request.identity)?
            };
            if let Some(row) = &row {
                let observation = fabric::observation::decode_versioned(row.raw.as_bytes())?;
                if row.origin != request.origin
                    || row.source_id != request.source_id
                    || observation.identity() != &request.identity
                {
                    return Err("canonical receipt mismatch".into());
                }
            }
            Ok(Response::ExactReceiptFound {
                authority: reads.authority.clone(),
                row,
            })
        }
        Request::Progress => {
            let mut frontiers = reads
                .frontiers
                .read()
                .map_err(|_| "canonical catalog lock")?
                .clone();
            frontiers.retain(|origin, _| allows(origin));
            Ok(Response::Progress {
                authority: reads.authority.clone(),
                frontiers,
            })
        }
        Request::ReceiptBatchReady { request } => {
            if !reader || !allows(&request.origin) {
                return Err("unauthorized origin".into());
            }
            request.validate()?;
            let readiness =
                receipt_batch_readiness(&request, reads, projection, projection_error, query_lease);
            Ok(Response::ReceiptBatchReady { readiness })
        }
        Request::ProjectionReady { request } => {
            if !reader {
                return Err("read credential required".into());
            }
            request.validate()?;
            let readiness = if allows(&request.origin) {
                receipt_readiness(&request, reads, projection, projection_error, query_lease)
            } else {
                ProjectionReadiness {
                    status: ProjectionStatus::Unavailable,
                    authority: None,
                    reason: ProjectionReason::UnknownOrigin,
                    custody_frontier: None,
                    projection_frontier: None,
                }
            };
            Ok(Response::ProjectionReady { readiness })
        }
        Request::IssueSegmentTicket {
            version,
            authority,
            origin,
            digest,
            start,
            end,
        } => {
            if !reader || reads.engine.is_some() || authority != reads.authority || !allows(&origin)
            {
                return Err("segment access unavailable".into());
            }
            let ticket = segment_ticket::issue(
                &reads.ticket_key,
                reads.ticket_epoch,
                version,
                authority,
                origin,
                digest,
                start,
                end,
            )?;
            Ok(Response::SegmentTicket { ticket })
        }
        Request::ReadSegmentChunk {
            ticket,
            offset,
            length,
        } => {
            if !reader
                || reads.engine.is_some()
                || ticket.authority != reads.authority
                || !allows(&ticket.origin)
            {
                return Err("segment access unavailable".into());
            }
            segment_ticket::verify(
                &reads.ticket_key,
                reads.ticket_epoch,
                &ticket,
                offset,
                length,
            )?;
            let cancel = reserve(reads, "segment-read", query_lease)?;
            let deadline = Instant::now() + Duration::from_secs(5);
            let projection = projection
                .try_lock()
                .map_err(|_| "projection segment unavailable")?;
            let bytes = projection.read_verified_segment_chunk(
                &fabric_query::transfer::SegmentChunkRequest {
                    active_authority: &reads.authority,
                    origin: &ticket.origin,
                    digest: &ticket.digest,
                    offset,
                    length,
                },
                &cancel,
                deadline,
            )?;
            Ok(Response::SegmentChunk { offset, bytes })
        }
        Request::Capabilities => Ok(Response::Capabilities {
            authority: reads.authority.clone(),
            schemas: vec![
                observation::VERSION,
                observation::VERSION_V3,
                observation::VERSION_V4,
                observation::VERSION_V5,
            ],
            origins: auth.nodes.keys().filter(|o| allows(o)).cloned().collect(),
            max_frame: canonical::MAX_FRAME,
            max_batch_records: canonical::MAX_BATCH,
        }),
        Request::Evidence { canonical_id } => {
            if !reader {
                return Err("read credential required".into());
            }
            let row = if reads.engine.is_some() {
                reads
                    .reader
                    .lock()
                    .map_err(|_| "canonical read lock")?
                    .evidence(canonical_id)?
            } else {
                canonical_state(ledger, reads)?.evidence(canonical_id)?
            }
            .filter(|r| allows(&r.origin));
            Ok(Response::Found { row })
        }
        Request::Cancel { query_id } => {
            if !reader {
                return Err("read credential required".into());
            }
            let slot = reads.queries.lock().map_err(|_| "query lock")?;
            if !slot.active || slot.id != query_id {
                return Err("query unavailable".into());
            }
            slot.cancel.store(true, Ordering::SeqCst);
            Ok(Response::Cancelled { query_id })
        }
        Request::Plan { mut request } => {
            if !reader {
                return Err("read credential required".into());
            }
            let canonical = prepare(&mut request, auth, reads)?;
            let cancel = reserve(reads, &request.query_id, query_lease)?;
            let deadline =
                Instant::now() + Duration::from_millis(request.budgets.timeout_ms.into());
            let plan = if let Some(engine) = &reads.engine {
                engine.plan(request, canonical, &cancel, deadline)?
            } else {
                if let Some(e) = &*projection_error
                    .lock()
                    .map_err(|_| "projection fault lock")?
                {
                    return Err(format!("analytical projection unavailable: {e}"));
                }
                projection
                    .try_lock()
                    .map_err(|_| "projection busy")?
                    .plan(request)?
            };
            Ok(Response::Plan { plan })
        }
        Request::QueryWithOperationVersion { .. } => unreachable!("normalized above"),
        Request::Query { mut request } => {
            if !reader {
                return Err("read credential required".into());
            }
            let canonical = prepare(&mut request, auth, reads)?;
            let output_limit = request.budgets.output_bytes as usize;
            let cancel = reserve(reads, &request.query_id, query_lease)?;
            let deadline =
                Instant::now() + Duration::from_millis(request.budgets.timeout_ms.into());
            let authority = request
                .authority
                .clone()
                .ok_or("unbound canonical authority")?;
            let mut response = if let Some(engine) = &reads.engine {
                engine.query(request, canonical.clone(), &cancel, deadline)?
            } else {
                loop {
                    if cancel.load(Ordering::SeqCst) {
                        return Err("query cancelled".into());
                    }
                    if Instant::now() >= deadline {
                        return Err(
                            "projection deadline; requested canonical fence unavailable".into()
                        );
                    }
                    if let Some(e) = &*projection_error
                        .lock()
                        .map_err(|_| "projection fault lock")?
                    {
                        return Err(format!("analytical projection unavailable: {e}"));
                    }
                    let p = projection.lock().map_err(|_| "projection lock")?;
                    let progress = p.progress();
                    if request
                        .snapshot
                        .iter()
                        .all(|(o, n)| progress.frontiers.get(o).copied().unwrap_or(0) >= *n)
                    {
                        break;
                    }
                    drop(p);
                    thread::sleep(Duration::from_millis(10));
                }
                projection
                    .lock()
                    .map_err(|_| "projection lock")?
                    .query_with_cancel_deadline(request, &cancel, deadline)?
            };
            response.coverage.canonical_frontier = canonical;
            response.coverage.canonical_authority = authority;
            for _ in 0..4 {
                let measured = serde_json::to_vec(&Response::Query {
                    response: response.clone(),
                })
                .map_err(|e| e.to_string())?
                .len();
                response.coverage.consumed.output_bytes = measured as u32;
            }
            let measured = serde_json::to_vec(&Response::Query {
                response: response.clone(),
            })
            .map_err(|e| e.to_string())?
            .len();
            if measured > output_limit || measured > canonical::MAX_FRAME {
                return Err("query response envelope byte budget".into());
            }
            if let Some(observation) = &mut measurement {
                observation.succeed();
            }
            Ok(Response::Query { response })
        }
    }
}
fn prepare(
    request: &mut QueryRequest,
    auth: &Auth,
    reads: &ReadState,
) -> Result<BTreeMap<String, u64>, String> {
    if request.scope.is_empty() {
        request.scope = auth.nodes.keys().cloned().collect()
    }
    request.validate()?;
    if request.scope.iter().any(|o| !auth.nodes.contains_key(o)) {
        return Err("unauthorized scope".into());
    }
    let mut canonical = reads
        .frontiers
        .read()
        .map_err(|_| "canonical catalog lock")?
        .clone();
    let authority = reads.authority.clone();
    if request.authority.as_ref().is_some_and(|a| a != &authority) {
        return Err("canonical authority mismatch".into());
    }
    request.authority = Some(authority);
    canonical.retain(|o, _| request.scope.contains(o));
    for origin in &request.scope {
        canonical.entry(origin.clone()).or_insert(0);
    }
    if request.snapshot.is_empty() && request.cursor.is_none() {
        request.snapshot = canonical.clone()
    }
    if request
        .snapshot
        .iter()
        .any(|(o, n)| !request.scope.contains(o) || *n > canonical.get(o).copied().unwrap_or(0))
    {
        return Err("requested canonical fence unavailable".into());
    }
    Ok(canonical)
}
