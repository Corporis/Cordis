# 0036 — SSH certificates

Status: proposed
Date: 2026-12-04
Phase: 4 (hosts)

## Context

Sites issue short-lived user certificates instead of installing keys:
CSC's MyCSC for Roihu, EuroHPC's EFP CA, Cloudflare Access, step-ca.
Servers are likewise vouched for by a host CA (`@cert-authority` in
`known_hosts`). OpenSSH, which logs in on a Mac (0028), handles both from
its own files. russh 0.63 does too: `authenticate_openssh_cert` logs in
with a certificate, and `check_server_key` is handed a host certificate
(`PublicKeyOrCertificate`) to verify.

## Decision (proposed)

- **User certificates travel with their key.** A certificate is public: a
  host's key may carry one (`<key>-cert.pub`), synced with the key in the
  library. A login offers the certificate when there is one, the plain
  key otherwise. Importing a key picks up the certificate beside it.
- **Expiry is shown, and said before it bites.** The host's page shows
  when its certificate expires. A login whose certificate has expired is
  refused here, before dialling, with a dialog naming the host and the
  date — the server would refuse it anyway, less clearly. Renewal is the
  site's own tool; Tether does not run it.
- **Host CAs are trusted as `known_hosts` says.** `@cert-authority` lines
  in `~/.ssh/known_hosts` are read (still never written), and a host whose
  certificate a listed CA signed for its name is trusted without the
  first-use question. A revoked or expired host certificate is refused,
  as a changed key is.

## Consequences

- Both login paths agree: OpenSSH on a Mac reads the same files.
- Nothing about certificates is secret; syncing one adds no exposure.
- Certificate *issuance* (OIDC device flows, `step ssh login`) stays out
  of scope.
