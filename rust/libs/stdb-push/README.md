# stdb-push

Server-side, visible mobile notifications for SpacetimeDB 2.19 modules. FCM HTTP v1 delivers to Android directly and
to iOS through APNs. Add `stdb-push` with your workspace's SpacetimeDB version and the `unstable` feature for
procedures. The [example module](../../examples/push/src/lib.rs) wires up registration, logout and a QA-only send.

## Targeting and token lifecycle

Use `PushExt` on a reducer context:

- `register_push_device(installation, token)` binds one FCM registration token to the caller identity and a stable
  app-generated installation UUID. Register after sign-in and whenever Firebase refreshes the token. Periodically
  re-register the current token to refresh its timestamp. One token can belong to only one installation and identity.
- `unregister_push_device(installation)` removes only the caller's row. Confirm the unregister call before clearing the
  session on logout, account switch or opt-out. If local session cleanup can happen offline, reconcile with the old
  account or obtain a new FCM token before registering under the new account. Keep notification text free of sensitive
  data because it can appear on lock screens and an already dispatched request can outlive sign-out.
- Call `queue_push(recipient, title, body)` from trusted server-side business logic after resolving the target identity
  from app state. When wrapping it in a client-callable reducer, apply app-level authentication, authorization and rate
  limits there. Propagate an enqueue error to roll back any rows already queued in the same transaction. The return count
  is the number of targeted installations, up to 16 per identity.

The private registry has no client view. A token change creates a new registration id. Queued jobs for a deleted or
replaced id are skipped, and an old response cannot delete its replacement. An FCM HTTP 404 with a typed
`UNREGISTERED` error removes that registration. Payload, project and APNs credential errors leave tokens intact.
Operators can prune old registrations based on `refreshed_at` using trusted maintenance code. See
[FCM token management](https://firebase.google.com/docs/cloud-messaging/manage-tokens) for how to set a staleness policy.

Delivery uses scheduled SpacetimeDB procedures with HTTP outside the transaction. Network errors, HTTP 408, 429 and
5xx retry up to two times with 60s and 120s minimum waits. Numeric `Retry-After` can extend the wait. An unsupported
`Retry-After` form stops retries for that delivery. The retry window closes one hour after enqueue, regardless of
FCM's own delivery lifetime. Each HTTP request has a ten-second timeout. A recovery job is scheduled before I/O
and cleared on a terminal result. Delivery can be duplicated if FCM accepts a request but its result is lost.
A crash before the initial transaction commits can lose the attempt. FCM acceptance does not confirm device delivery.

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

The native mocked HTTP tests cover helper authorization, the FCM HTTP v1 request, retry classification and invalid-token
handling. Before enabling production sends, use a private deployment of the example to register signed-in test
installations. Verify receipt on Android and iOS, token refresh and logout, and that a second identity cannot register
an already-owned token or unregister the first identity's device. Confirm that the helper and SpacetimeDB logs contain
no secrets or device tokens.
