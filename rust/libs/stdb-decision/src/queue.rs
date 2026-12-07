use crate::{
    DecisionCredentials, DecisionProviderV1, DecisionRequestV1, DecisionResponseV1, client,
    hook::{self, DecisionKeyQuery},
    types::validate_text,
};
use spacetimedb::{Identity, ProcedureContext, ReducerContext, SpacetimeType, Table, Timestamp};
use std::time::Duration;
use stdb_error::{DbError, DbResult, ResultExt};
use stdb_signal::{Signal, SignalExt};
use stdb_validate::{ValidateExt, validate};

const MAX_TAG_LEN: usize = 256;
const MAX_CREDENTIAL_REF_LEN: usize = 128;
const MAX_ATTEMPTS: u32 = 10;
const MIN_RETRY_DELAY_MILLIS: u64 = 2_000;
const MAX_RETRY_DELAY_MILLIS: u64 = 3_600_000;
const DEFAULT_RETRY_DELAY_MILLIS: u64 = 10_000;
/// Time allowed between the commit that schedules the next try and the moment the host starts the HTTP call. The
/// host starts the call's timer only then, so the lease on a try has to outlast the timeout by this much.
const LEASE_MARGIN: Duration = Duration::from_secs(5);

/// How often a queued request is tried, and how long to wait between tries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, SpacetimeType)]
pub struct DecisionRetryV1 {
    /// Total tries, from 1 (no retry) to 10.
    pub max_attempts: u32,
    /// Wait between the start of one try and the start of the next, from 2 seconds to 1 hour.
    ///
    /// Before each HTTP call, the queue schedules the next try after the greater of this delay and the timeout
    /// returned by the credentials function for the current try ([`DecisionCredentials::timeout`]) plus a
    /// 5-second margin for the host to start the call. That is a lease: the next try starts only after it
    /// expires, so the previous call has ended by then. A try that settles after the next one started is
    /// ignored and writes nothing, so a request is never failed or completed by a try that no longer owns it.
    ///
    /// The retry settings give a planning estimate, not a wall-clock bound: the effective delay can be
    /// longer than requested, scheduler dispatch can lag, and a try that dies while resolving credentials is
    /// recovered after at least 185 seconds. Enforce the real cutoff with your own deadline.
    pub delay_millis: u64,
}

impl DecisionRetryV1 {
    /// One try. A try that never finishes still ends as a `Failed` outcome after the default delay of 10 seconds, or
    /// after the per-try timeout plus the 5-second margin when that is longer.
    pub const ONCE: Self = Self {
        max_attempts: 1,
        delay_millis: DEFAULT_RETRY_DELAY_MILLIS,
    };

    /// Checks the attempt count and the delay bounds.
    #[must_use = "a validation result must be checked"]
    pub fn validate(&self) -> DbResult<()> {
        validate()
            .number()
            .name("retry.max_attempts")
            .range(1..=MAX_ATTEMPTS)
            .validate(self.max_attempts)?;
        validate()
            .number()
            .name("retry.delay_millis")
            .range(MIN_RETRY_DELAY_MILLIS..=MAX_RETRY_DELAY_MILLIS)
            .validate(self.delay_millis)?;
        Ok(())
    }
}

/// How a queued request ended. A provider or network failure is an outcome, not a lost request.
#[derive(Debug, Clone, PartialEq, SpacetimeType)]
pub enum DecisionOutcomeV1 {
    /// The provider answered.
    Succeeded(DecisionResponseV1),
    /// The error message, including the `E###` code.
    Failed(String),
}

#[expect(
    unused_qualifications,
    missing_docs,
    reason = "the table and procedure macros generate undocumented items with fully qualified paths that the lints blame on the attribute"
)]
mod table {
    use super::{DecisionOutcomeV1, DecisionProviderV1, DecisionRequestV1, DecisionRetryV1, run};
    use spacetimedb::{Identity, ProcedureContext, ScheduleAt, Timestamp, procedure, table};

    /// A request that has no outcome yet. The row stays until the result is saved, so a try that dies
    /// half-way can be picked up again.
    #[table(
        accessor = stdb_decision_request_v1,
        name = "stdb_decision_request_v1",
        private,
        cache_policy = required_on_disk
    )]
    #[derive(Debug)]
    pub struct StdbDecisionRequestV1 {
        /// Id handed back by the queue call.
        #[primary_key]
        #[auto_inc]
        pub request_id: u64,
        /// Who queued it. In the scheduled procedure, `ctx.sender()` is the module itself.
        pub requester: Identity,
        /// What was asked.
        pub request: DecisionRequestV1,
        /// Opaque text that comes back in [`DecisionCompletedV1`](super::DecisionCompletedV1), for example the id of the row you are deciding on.
        pub tag: String,
        /// How many tries and how long to wait between them.
        pub retry: DecisionRetryV1,
        /// Tries started so far.
        pub attempts: u32,
        /// When the request was queued.
        pub created_at: Timestamp,
        /// The reference given when queuing, passed to the credentials function on every try. Not a key.
        #[default("")]
        pub credential_ref: String,
    }

    /// One scheduled try of a request. The scheduler deletes the row before the procedure starts, which is
    /// why the request itself lives in [`StdbDecisionRequestV1`].
    #[table(
        accessor = stdb_decision_attempt_v1,
        name = "stdb_decision_attempt_v1",
        private,
        cache_policy = required_on_disk,
        scheduled(stdb_decision_attempt_run_v1)
    )]
    #[derive(Debug)]
    pub struct StdbDecisionAttemptV1 {
        /// Id of the attempt row.
        #[primary_key]
        #[auto_inc]
        pub attempt_id: u64,
        /// When the try runs.
        pub scheduled_at: ScheduleAt,
        /// Request this try belongs to.
        pub request_id: u64,
    }

    /// The outcome of one request. Delete the row once your handler has used it.
    #[table(accessor = stdb_decision_result_v1, name = "stdb_decision_result_v1", private, cache_policy = required_on_disk)]
    #[derive(Debug)]
    pub struct StdbDecisionResultV1 {
        /// Id of the request that produced this result.
        #[primary_key]
        pub request_id: u64,
        /// Who queued the request.
        pub requester: Identity,
        /// Who answered.
        pub provider: DecisionProviderV1,
        /// The tag given when queuing.
        pub tag: String,
        /// How the request ended.
        pub outcome: DecisionOutcomeV1,
        /// Tries started.
        pub attempts: u32,
        /// When the request was queued.
        pub requested_at: Timestamp,
        /// When the outcome was saved.
        pub completed_at: Timestamp,
    }

    /// Runs one scheduled try of a request.
    #[procedure(name = "stdb_decision_attempt_run_v1")]
    #[expect(
        clippy::panic,
        reason = "a scheduled procedure has no caller, so a panic is the only way to reach the module log"
    )]
    pub fn stdb_decision_attempt_run_v1(ctx: &mut ProcedureContext, job: StdbDecisionAttemptV1) {
        // Nobody reads a scheduled procedure's return value, so a failure is raised as a panic to reach the module log.
        if let Err(err) = run(ctx, job.request_id) {
            panic!("decision request {} failed to complete: {err}", job.request_id);
        }
    }
}

pub use table::{
    StdbDecisionAttemptV1, StdbDecisionRequestV1, StdbDecisionResultV1, stdb_decision_attempt_run_v1, stdb_decision_attempt_v1,
    stdb_decision_request_v1, stdb_decision_result_v1,
};

/// Emitted through `stdb-signal` once the result row is saved, exactly once per request. Handle it in
/// your route: that handler is the code that runs when the answer returns, in its own transaction, like a reducer.
#[derive(Debug, Clone)]
pub struct DecisionCompletedV1 {
    /// Id of the request.
    pub request_id: u64,
    /// Who queued the request.
    pub requester: Identity,
    /// The tag given when queuing.
    pub tag: String,
    /// How the request ended.
    pub outcome: DecisionOutcomeV1,
    /// Tries started.
    pub attempts: u32,
}
impl Signal for DecisionCompletedV1 {}

/// Workflow 2: queue a request from any reducer. A scheduled procedure calls the provider, saves the
/// result and emits [`DecisionCompletedV1`].
pub trait DecisionQueueExt {
    /// Queues `request` for one try and returns its `request_id`. The request runs after the current
    /// transaction commits, and is dropped if the transaction rolls back.
    ///
    /// `credential_ref` is an opaque text of 0 to 128 characters that comes back to your credentials function in
    /// [`DecisionKeyQuery`], for example `"user"` or `"team:42"`. Empty means the app's default. It is not a key.
    ///
    /// Fails right away when the request is invalid or the credentials function fails, for example because the
    /// module has no API key for the provider.
    fn request_decision(&self, request: DecisionRequestV1, tag: &str, credential_ref: &str) -> DbResult<u64> {
        self.request_decision_with_retry(request, tag, credential_ref, DecisionRetryV1::ONCE)
    }

    /// Like [`Self::request_decision`], and tries again after `retry.delay_millis` when a try fails in a way
    /// that can pass: no connection, a timeout, a rate limit or a provider-side error. A rejected key, a bad
    /// request or an answer that doesn't parse is final on the first try.
    ///
    /// The provider can be called more than once for one request. The handler still runs once.
    fn request_decision_with_retry(
        &self,
        request: DecisionRequestV1,
        tag: &str,
        credential_ref: &str,
        retry: DecisionRetryV1,
    ) -> DbResult<u64>;
}

impl DecisionQueueExt for ReducerContext {
    fn request_decision_with_retry(
        &self,
        request: DecisionRequestV1,
        tag: &str,
        credential_ref: &str,
        retry: DecisionRetryV1,
    ) -> DbResult<u64> {
        validate_queued(&request, tag, credential_ref, &retry)?;

        let provider = request.provider;
        enqueue_credentials(self, provider, credential_ref)?;

        let queued = self
            .db
            .stdb_decision_request_v1()
            .try_insert(StdbDecisionRequestV1 {
                request_id: 0,
                requester: self.sender(),
                request,
                tag: tag.to_string(),
                retry,
                attempts: 0,
                created_at: self.timestamp,
                credential_ref: credential_ref.to_string(),
            })
            .map_internal_ctx(format!("failed to queue a {} decision request", provider.label()))?;
        schedule_attempt(self, queued.request_id, Duration::ZERO)?;

        log::debug!(
            "decision request queued: request_id={}, provider={}, sender={}",
            queued.request_id,
            provider.label(),
            queued.requester
        );
        Ok(queued.request_id)
    }
}

#[must_use = "a validation result must be checked"]
fn validate_queued(request: &DecisionRequestV1, tag: &str, credential_ref: &str, retry: &DecisionRetryV1) -> DbResult<()> {
    request.validate()?;
    validate_text("tag", tag, 0, MAX_TAG_LEN)?;
    validate()
        .string()
        .name("credential_ref")
        .max(MAX_CREDENTIAL_REF_LEN)
        .validate(credential_ref)?;
    retry.validate()
}

fn lease(delay_millis: u64, timeout: Duration) -> Duration {
    Duration::from_millis(delay_millis).max(timeout + LEASE_MARGIN)
}

/// A try may write only while the request still carries the attempt number it started with. A later try bumps
/// the number, and a finished request has no row.
fn owns_try(current_attempts: Option<u32>, attempt: u32) -> bool {
    current_attempts == Some(attempt)
}

fn key_query(provider: DecisionProviderV1, requester: Identity, credential_ref: &str) -> DecisionKeyQuery {
    DecisionKeyQuery {
        provider,
        requester,
        credential_ref: credential_ref.to_string(),
    }
}

fn enqueue_credentials(
    ctx: &ReducerContext,
    provider: DecisionProviderV1,
    credential_ref: &str,
) -> DbResult<DecisionCredentials> {
    hook::credentials(ctx, &key_query(provider, ctx.sender(), credential_ref))
}

fn attempt_credentials(tx: &ReducerContext, query: &DecisionKeyQuery) -> Result<DecisionCredentials, client::Failure> {
    hook::credentials(tx, query).map_err(client::Failure::permanent)
}

fn schedule_attempt(ctx: &ReducerContext, request_id: u64, delay: Duration) -> DbResult<u64> {
    ctx.db
        .stdb_decision_attempt_v1()
        .try_insert(StdbDecisionAttemptV1 {
            attempt_id: 0,
            scheduled_at: (ctx.timestamp + delay).into(),
            request_id,
        })
        .map(|attempt| attempt.attempt_id)
        .map_internal_ctx(format!("failed to schedule a try of decision request {request_id}"))
}

/// What the request needs when one of its scheduled tries fires.
enum Step {
    /// Already has a result. This try was the safety net of one that finished.
    Done,
    /// Call the provider.
    Try {
        request: DecisionRequestV1,
        query: DecisionKeyQuery,
        recovery_id: u64,
        delay_millis: u64,
        attempts: u32,
        max_attempts: u32,
    },
    /// Every try was started and none saved a result, so the last one died half-way.
    Abandoned { attempts: u32 },
}

fn run(ctx: &mut ProcedureContext, request_id: u64) -> DbResult<()> {
    ctx.require_internal_access()?;

    match ctx.try_with_tx(|tx| begin_attempt(tx, request_id))? {
        Step::Done => Ok(()),
        Step::Abandoned { attempts } => {
            let error = DbError::internal(format!("no answer after {attempts} tries; the last one did not finish"));
            finish(ctx, request_id, attempts, DecisionOutcomeV1::Failed(error.to_string()))
        },
        Step::Try {
            request,
            query,
            recovery_id,
            delay_millis,
            attempts,
            max_attempts,
        } => match ctx
            .try_with_tx(|tx| prepare_call(tx, &query, request_id, recovery_id, delay_millis))
            .and_then(|credentials| {
                credentials
                    .map(|credentials| client::attempt(ctx, &credentials, &request))
                    .transpose()
            }) {
            Ok(Some(response)) => finish(ctx, request_id, attempts, DecisionOutcomeV1::Succeeded(response)),
            Ok(None) => Ok(()),
            Err(failure) => {
                log::warn!(
                    "decision request failed: request_id={request_id}, provider={}, try={attempts}/{max_attempts}, error={}",
                    request.provider.label(),
                    failure.error
                );
                match settle(&failure, attempts, max_attempts) {
                    Settlement::Retry => Ok(()),
                    Settlement::Finish(outcome) => finish(ctx, request_id, attempts, outcome),
                }
            },
        },
    }
}

/// What to do with a try that failed.
#[derive(Debug, PartialEq)]
enum Settlement {
    Retry,
    Finish(DecisionOutcomeV1),
}

fn settle(failure: &client::Failure, attempts: u32, max_attempts: u32) -> Settlement {
    if will_retry(failure.transient, attempts, max_attempts) {
        return Settlement::Retry;
    }
    Settlement::Finish(DecisionOutcomeV1::Failed(failure.error.to_string()))
}

fn will_retry(transient: bool, attempts: u32, max_attempts: u32) -> bool {
    transient && attempts < max_attempts
}

/// Counts the try and schedules the next one before the provider is called. If this try dies, fails in a
/// way that can pass, or the host restarts, the scheduled one takes over. If it saves a result, the
/// scheduled one finds no request and does nothing.
fn begin_attempt(ctx: &ReducerContext, request_id: u64) -> DbResult<Step> {
    let Some(mut queued) = ctx.db.stdb_decision_request_v1().request_id().find(request_id) else {
        return Ok(Step::Done);
    };
    if queued.attempts >= queued.retry.max_attempts {
        return Ok(Step::Abandoned {
            attempts: queued.attempts,
        });
    }

    queued.attempts += 1;
    let queued = ctx.db.stdb_decision_request_v1().request_id().update(queued);
    let recovery_id = schedule_attempt(
        ctx,
        request_id,
        lease(queued.retry.delay_millis, crate::credentials::MAX_TIMEOUT),
    )?;

    Ok(Step::Try {
        query: attempt_query(&queued),
        recovery_id,
        delay_millis: queued.retry.delay_millis,
        attempts: queued.attempts,
        max_attempts: queued.retry.max_attempts,
        request: queued.request,
    })
}

fn attempt_query(queued: &StdbDecisionRequestV1) -> DecisionKeyQuery {
    key_query(queued.request.provider, queued.requester, &queued.credential_ref)
}

/// Replace the recovery attempt only after the credentials function returns, so a panic in the hook leaves the
/// recovery attempt scheduled. If it already fired, this procedure no longer owns the try. The new one is the lease
/// on the HTTP call that follows this commit.
fn prepare_call(
    ctx: &ReducerContext,
    query: &DecisionKeyQuery,
    request_id: u64,
    recovery_id: u64,
    delay_millis: u64,
) -> Result<Option<DecisionCredentials>, client::Failure> {
    if !ctx.db.stdb_decision_attempt_v1().attempt_id().delete(recovery_id) {
        return Ok(None);
    }

    let credentials = attempt_credentials(ctx, query)?;
    schedule_attempt(ctx, request_id, lease(delay_millis, credentials.timeout_value()))
        .map_err(client::Failure::permanent)?;
    Ok(Some(credentials))
}

fn finish(ctx: &mut ProcedureContext, request_id: u64, attempt: u32, outcome: DecisionOutcomeV1) -> DbResult<()> {
    let completed_at = ctx.timestamp;
    // The result is saved in its own transaction, before the handler runs, so a failing handler can't lose it.
    let Some(completed) = ctx.try_with_tx(|tx| save_result(tx, request_id, attempt, &outcome, completed_at))? else {
        return Ok(());
    };

    ctx.try_with_tx(|tx| tx.emit(completed.clone()))
        .map_internal_ctx(format!("the handler of decision request {request_id} failed"))
}

/// Moves the request to the result table. Returns `None` when another try already did or a later try owns the
/// request, so the handler runs once per request and a stale try writes nothing.
fn save_result(
    ctx: &ReducerContext,
    request_id: u64,
    attempt: u32,
    outcome: &DecisionOutcomeV1,
    completed_at: Timestamp,
) -> DbResult<Option<DecisionCompletedV1>> {
    let Some(queued) = ctx.db.stdb_decision_request_v1().request_id().find(request_id) else {
        return Ok(None);
    };
    if !owns_try(Some(queued.attempts), attempt) {
        return Ok(None);
    }
    ctx.db.stdb_decision_request_v1().request_id().delete(request_id);

    let result = ctx
        .db
        .stdb_decision_result_v1()
        .try_insert(StdbDecisionResultV1 {
            request_id,
            requester: queued.requester,
            provider: queued.request.provider,
            tag: queued.tag,
            outcome: outcome.clone(),
            attempts: queued.attempts,
            requested_at: queued.created_at,
            completed_at,
        })
        .map_internal_ctx(format!("failed to save the result of decision request {request_id}"))?;

    Ok(Some(DecisionCompletedV1 {
        request_id,
        requester: result.requester,
        tag: result.tag,
        outcome: result.outcome,
        attempts: result.attempts,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::fixtures::request;

    fn retry(max_attempts: u32, delay_millis: u64) -> DecisionRetryV1 {
        DecisionRetryV1 {
            max_attempts,
            delay_millis,
        }
    }

    #[test]
    fn accepts_a_valid_request_with_an_empty_tag() {
        assert!(validate_queued(&request(DecisionProviderV1::Jev), "", "", &DecisionRetryV1::ONCE).is_ok());
    }

    #[test]
    fn rejects_a_tag_that_is_too_long() {
        let tag = "t".repeat(257);

        let err = validate_queued(&request(DecisionProviderV1::Jev), &tag, "", &DecisionRetryV1::ONCE)
            .unwrap_err()
            .to_string();

        assert_eq!(err, "E418: Field 'tag' must be at most 256");
    }

    #[test]
    fn rejects_an_invalid_request_before_checking_the_tag() {
        let mut invalid = request(DecisionProviderV1::OpenAi);
        invalid.questions.clear();

        let err = validate_queued(&invalid, "ok", "", &DecisionRetryV1::ONCE)
            .unwrap_err()
            .to_string();

        assert!(err.contains("Field 'questions'"), "{err}");
    }

    #[test]
    fn accepts_the_retry_limits() {
        assert!(retry(1, 2_000).validate().is_ok());
        assert!(retry(10, 3_600_000).validate().is_ok());
    }

    #[test]
    fn rejects_zero_or_too_many_attempts() {
        assert_eq!(
            retry(0, 5_000).validate().unwrap_err().to_string(),
            "E418: Field 'retry.max_attempts' must be at least 1"
        );
        assert_eq!(
            retry(11, 5_000).validate().unwrap_err().to_string(),
            "E418: Field 'retry.max_attempts' must be at most 10"
        );
    }

    #[test]
    fn rejects_a_delay_that_could_overlap_a_running_try() {
        let err = retry(3, 1_999).validate().unwrap_err().to_string();

        assert_eq!(err, "E418: Field 'retry.delay_millis' must be at least 2000");
    }

    #[test]
    fn a_delay_shorter_than_the_timeout_and_margin_is_raised_to_them_and_a_longer_one_is_kept() {
        let timeout = Duration::from_micros(30_000_500);

        assert_eq!(lease(5_000, timeout), timeout + LEASE_MARGIN);
        assert_eq!(lease(60_000, timeout), Duration::from_secs(60));
    }

    #[test]
    fn the_watchdog_cannot_fire_before_a_call_that_the_host_starts_late_has_ended() {
        let default_timeout = Duration::from_secs(10);
        for (delay_millis, timeout) in [
            (DEFAULT_RETRY_DELAY_MILLIS, default_timeout),
            (MIN_RETRY_DELAY_MILLIS, default_timeout),
            (5_000, Duration::from_secs(180)),
        ] {
            let prepared_at = Duration::ZERO;
            let http_started_at = prepared_at + LEASE_MARGIN;
            let http_ends_at = http_started_at + timeout;

            let watchdog_fires_at = prepared_at + lease(delay_millis, timeout);

            assert!(
                watchdog_fires_at >= http_ends_at,
                "delay {delay_millis} ms, timeout {timeout:?}: watchdog at {watchdog_fires_at:?}, call ends at {http_ends_at:?}"
            );
        }
    }

    #[test]
    fn a_try_that_settles_after_a_later_try_started_or_after_the_request_ended_owns_nothing() {
        assert!(owns_try(Some(1), 1));
        assert!(!owns_try(Some(2), 1), "the watchdog already started the next try");
        assert!(!owns_try(None, 1), "the request already has its result");
    }

    #[test]
    fn retries_only_transient_failures_with_tries_left() {
        assert!(will_retry(true, 1, 3));
        assert!(will_retry(true, 2, 3));
        assert!(!will_retry(true, 3, 3), "the last try is final");
        assert!(!will_retry(false, 1, 3), "a permanent failure is final on the first try");
        assert!(!will_retry(true, 1, 1), "one try means no retry");
    }

    #[test]
    fn the_credential_ref_is_limited_to_128_characters_not_bytes() {
        let jev = request(DecisionProviderV1::Jev);

        for unit in ["r", "é", "日"] {
            assert!(
                validate_queued(&jev, "", &unit.repeat(128), &DecisionRetryV1::ONCE).is_ok(),
                "{unit}"
            );
            let err = validate_queued(&jev, "", &unit.repeat(129), &DecisionRetryV1::ONCE)
                .unwrap_err()
                .to_string();
            assert_eq!(err, "E418: Field 'credential_ref' must be at most 128", "{unit}");
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    mod native_hook {
        use super::*;

        thread_local! {
            static SEEN: std::cell::RefCell<Vec<DecisionKeyQuery>> = const { std::cell::RefCell::new(Vec::new()) };
        }

        fn recording_keys(_ctx: &ReducerContext, query: &DecisionKeyQuery) -> DbResult<DecisionCredentials> {
            SEEN.with(|seen| seen.borrow_mut().push(query.clone()));
            match query.credential_ref.as_str() {
                "deleted" => Err(DbError::NotFound("no OpenAI key is registered for this user".to_string())),
                _ => DecisionCredentials::new("fake-test-key"),
            }
        }

        fn seen() -> Vec<DecisionKeyQuery> {
            SEEN.with(|seen| std::mem::take(&mut *seen.borrow_mut()))
        }

        fn stored(requester: Identity, credential_ref: &str) -> StdbDecisionRequestV1 {
            StdbDecisionRequestV1 {
                request_id: 1,
                requester,
                request: request(DecisionProviderV1::OpenAi),
                tag: String::new(),
                retry: DecisionRetryV1::ONCE,
                attempts: 1,
                created_at: Timestamp::UNIX_EPOCH,
                credential_ref: credential_ref.to_string(),
            }
        }

        #[test]
        fn the_function_gets_the_sender_at_enqueue_and_the_stored_requester_at_attempt() {
            hook::set_native_credentials(Some(recording_keys));
            let ctx = ReducerContext::__dummy();
            let requester = Identity::from_byte_array([9; 32]);
            assert_ne!(ctx.sender(), requester);

            enqueue_credentials(&ctx, DecisionProviderV1::OpenAi, "team:42").unwrap();
            attempt_credentials(&ctx, &attempt_query(&stored(requester, "team:42"))).unwrap();

            let enqueued = key_query(DecisionProviderV1::OpenAi, ctx.sender(), "team:42");
            let attempted = key_query(DecisionProviderV1::OpenAi, requester, "team:42");
            assert_eq!(seen(), vec![enqueued, attempted]);
            hook::set_native_credentials(None);
        }

        #[test]
        fn a_key_deleted_before_the_try_ends_the_request_as_failed_with_the_function_error() {
            hook::set_native_credentials(Some(recording_keys));
            let ctx = ReducerContext::__dummy();
            let query = attempt_query(&stored(Identity::from_byte_array([9; 32]), "deleted"));

            let failure = attempt_credentials(&ctx, &query).unwrap_err();

            assert_eq!(
                settle(&failure, 1, 3),
                Settlement::Finish(DecisionOutcomeV1::Failed(
                    "E404: no OpenAI key is registered for this user".to_string()
                ))
            );
            seen();
            hook::set_native_credentials(None);
        }
    }
}
