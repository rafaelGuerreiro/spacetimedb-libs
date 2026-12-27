# stdb-push

Server-side, visible mobile notifications for SpacetimeDB 2.19 modules. FCM HTTP v1 delivers to Android directly and
to iOS through APNs. Add `stdb-push` with your workspace's SpacetimeDB version and the `unstable` feature for
procedures. The [example module](../../examples/push/src/lib.rs) wires up registration, logout and a QA-only send.

## Verified registration

Set `STDB_PUSH_REGISTRATION_VERIFIER` to the lowercase hex SpacetimeDB identity of a dedicated trusted backend.
Keep that identity's credential on the backend. The example's `register_verified_push` reducer commits an attested
binding only when SpacetimeDB authenticates the caller as that identity. An unset verifier disables registration.
The owner uses their own identity to unregister. The token-minting helper requires no access to the verifier credential.

The backend must verify each first claim, reclaim, refresh and token change. Derive `owner` from an authenticated
app session and bind the installation and exact token to that session. A client-supplied UUID, FCM token, or account
ID is insufficient proof. One way to implement the verifier is a possession challenge:

1. Authenticate the user and installation session, then use the verifier credential to call the example's
   `issue_push_installation(owner, installation)` before issuing the challenge. Store the returned generation with a
   short-lived, rate-limited pending claim. Bind a random, single-use nonce to that generation, owner, installation,
   app/project and exact FCM token. Use the issuance ID and revision returned to the backend.
2. Send the nonce in an FCM data message to that token. The app returns it over the authenticated installation
   session. Never disclose the nonce to the claimant in the initial claim response.
3. Check the exact pending binding and active session, consume the nonce once, and call
   `register_verified_push_device(owner, installation, expected_generation, token)` through the example reducer
   with the stored generation. The database advances the generation in the same transaction as the binding.
   Logout retires an issued installation, even before the first registration commits. Later issuance uses a new
   ID, so a retired proof cannot match a recreated installation.
4. If the acknowledgement is lost, resend only the same tuple and captured generation. A generation conflict leaves
   the current binding untouched. It can mean the original write committed, another binding committed, or the owner
   logged out. Treat it as a terminal outcome for that proof. Start a new authenticated challenge if the session
   is still active and needs to register. Invalidate pending challenges when their session ends.

Deploy the verifier separately. The example shows the SpacetimeDB trust boundary and requires a verifier that
actually checks possession. A backend that blindly forwards client-supplied tuples would bypass this boundary.

## Targeting and token lifecycle

- Verify and register after sign-in and whenever Firebase refreshes the token. Refresh periodically to keep the
  timestamp current. Each token can belong to one installation and identity.
- `unregister_push_device(installation)` removes only the caller's row. Confirm the unregister call before clearing the
  session on logout, account switch or opt-out. For offline cleanup, reconcile the old account or obtain a fresh FCM
  token and verify its binding before registering under the new account. Keep notification content free of sensitive
  data. It can appear on lock screens, and an already dispatched request can outlive sign-out.
- Call `queue_push(recipient, title, body)` from trusted server-side business logic after resolving the target identity
  from app state. Apply app authorization and rate limits around any client-callable wrapper. Propagate enqueue
  errors to roll back the transaction. The return value counts targeted installations, up to 16 per identity.

The private registry and installation generations have no client views. Logout for an unknown installation does
no database writes. Only the verifier can issue installation rows, and each owner can retain at most 32. At the
limit, issuing a new installation retires the oldest issuance without an active registration. This allows stale
or abandoned proofs to make room while keeping active bindings. An evicted proof needs a new authenticated
challenge. The separate limit of 16 active devices still applies.

Each verified write, including a refresh, creates a new registration ID. Pending jobs for removed registrations
are discarded, and an old response cannot delete a replacement. An FCM HTTP 404 with typed
`UNREGISTERED` or an unambiguous typed FCM `INVALID_ARGUMENT` HTTP 400 removes the targeted registration. The 400
rule applies to the crate's fixed, validated notification shape and excludes generic or mixed payload errors.
Credential and project failures preserve registrations. Operators can prune old rows by `refreshed_at`.
[FCM token management](https://firebase.google.com/docs/cloud-messaging/manage-tokens)

## Pending delivery and retries

Enqueue writes a durable private outbox row per target in the reducer transaction and ensures a recurring sweep exists.
The sweep checks a due-time index in bounded batches. Each claim advances the attempt and leases the row for up to 45
seconds before starting HTTP outside the transaction. If the host stops before a claim, the row stays due. If the host
stops after a claim, another sweep can reclaim it when the lease expires. Settlement must match the current unexpired
lease and attempt before updating the outbox or deleting an invalid registration.

Network errors, HTTP 408, 429 and 5xx retry within a budget of three attempts and one hour from enqueue. Completed
transient attempts wait at least 60s and 120s before the next claim. A numeric `Retry-After` can extend the wait,
and an unsupported form ends the delivery. Each HTTP request has a ten-second timeout. An expired lease consumes
an attempt. Ambiguous HTTP results can produce duplicate notifications, including when recovery resends a request
FCM already accepted. Acceptance by FCM does not confirm device delivery.

## Deploying credentials

1. Enable the Firebase Cloud Messaging API for your project. Deploy a trusted HTTPS credential helper. Use an official
   Google auth library and Application Default Credentials backed by a workload identity or attached service account.
   Give that principal only the FCM send permissions it needs in the target project and request the
   `https://www.googleapis.com/auth/firebase.messaging` OAuth scope.
2. The helper accepts an authenticated `POST` with `Authorization: Bearer <helper-secret>` and an empty JSON object.
   It replies with `{"access_token":"<short-lived Google OAuth access token>"}` on success. Configure it to mint only
   the fixed project's messaging credentials, reject unauthenticated requests, enforce rate limits, and keep secrets
   and response bodies out of logs. Serve the final HTTPS URL directly. The helper can cache a token until shortly
   before expiry. It receives no device tokens or notification text.
3. Supply `STDB_PUSH_PROJECT_ID`, `STDB_PUSH_TOKEN_HELPER_URL`, and `STDB_PUSH_TOKEN_HELPER_SECRET` as declared
   module environment values from a trusted deployment shell backed by your secret store. Keep secrets out of config
   files, shell history, source and command-line arguments. Restrict access to the database owner and deployment
   operators who can inspect module environment values. Rotate the helper secret with an environment-only publish
   (`spacetime publish --env-only <database>`). The Google signing credential stays outside the database.
4. Allow HTTPS egress from the SpacetimeDB host to the helper and `fcm.googleapis.com`. An unset or malformed
   configuration produces a terminal failure when a scheduled delivery runs.

See the [FCM HTTP v1 authorization guide](https://firebase.google.com/docs/cloud-messaging/send/v1-api) and
[SpacetimeDB environment variables](https://spacetimedb.com/docs/databases/environment-variables/).

## iOS delivery through APNs

Register the iOS bundle id in the same Firebase project and install its Firebase configuration and Messaging SDK.
Enable the Push Notifications capability in Xcode. On the device, request notification permission, register for remote
notifications, and obtain the FCM registration token through Firebase Messaging. If the SDK does not automatically
map the APNs token (for example, when swizzling is disabled), pass the APNs token to Firebase Messaging yourself.
Upload the APNs authentication key in Firebase Project Settings under Cloud Messaging for that iOS app, using the
matching Apple team and key identifiers. Verify both your development and production signing environments on devices.
Android also needs its Firebase Messaging setup, a current FCM token and notification permission where required.
See the [Firebase Apple setup guide](https://firebase.google.com/docs/cloud-messaging/ios/get-started).

## Provider alternatives

- **Amazon SNS** can use FCM tokens for Android and raw APNs tokens for iOS. Provision platform applications and
  credentials, then maintain SNS platform endpoint ARNs and re-enable or replace them when tokens rotate.
  [SNS platform endpoints](https://docs.aws.amazon.com/sns/latest/dg/mobile-platform-endpoint.html)
- **OneSignal** provides a managed Android and iOS integration. Adopt its SDK and target its subscription ids or
  app-managed user aliases. Its API credential and subscription lifecycle belong to that integration.
  [OneSignal subscriptions](https://documentation.onesignal.com/docs/en/subscriptions)
- **Direct APNs** can use existing raw Apple device tokens. A trusted sender needs APNs credentials, bundle topic,
  the correct sandbox or production endpoint, and HTTP/2. Android still needs a provider such as FCM.
  [Apple APNs requests](https://developer.apple.com/documentation/usernotifications/sending-notification-requests-to-apns)

Apps currently uploading raw APNs tokens must integrate Firebase Messaging and register the resulting FCM token for
this crate. There is no server-side conversion of a raw APNs token into an FCM registration. If the app must continue
registering raw Apple tokens, use a sender with explicit APNs support.

## Verification

The native tests cover the verifier identity gate, claim recovery, stale lease fencing, retry deadlines and mocked FCM
transport. Before enabling production sends, verify the backend possession challenge on the target host. Confirm
direct registration, an incorrect nonce, replay, and cross-account claims fail. Verify unknown logout leaves
storage unchanged and new issuance at capacity retires only an unbound slot. Delay a verified completion across
rotation and logout before the first binding. Retry a completion after it commits and verify the generation conflict
leaves the newer state intact. Exercise rotation and logout while a delivery is in flight. Restart the host before claim and after dispatch to confirm recovery and fencing. Verify
visible delivery and token refresh on physical Android and iOS devices, and inspect runtime logs for credential and
token redaction. Deploy the self-send example only in private QA environments.