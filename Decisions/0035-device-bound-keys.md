# 0035 — Device-bound keys

Status: accepted
Date: 2026-12-04
Phase: 4 (hosts)

## Context

A host's private key, password and one-time-code seed are equals and
travel with the library: what one device keeps, the others log in with,
and letting go of one here lets go of it everywhere. Termius (SSH ID),
Blink and Secretive offer the other model: a key made in the Secure
Enclave (or on a FIDO2 token) that can never leave the device, with only
its public half shared. People who are told by their site that keys must
not be copied between machines need that model.

russh signs through an external signer (`authenticate_publickey_with`,
`authenticate_certificate_with` take an `auth::Signer`), so a key the
Secure Enclave holds can log in without its private half reaching Cordis.
On a Mac the login is OpenSSH's (0028), which reaches such a key through
an agent socket (`IdentityAgent`), as Secretive does.

## Decision

A host may use **this device's key** instead of a library key:

- Each device makes its own P-256 key in its Secure Enclave on first use,
  biometry or passcode to sign. It is never exported, synced or backed up.
- The host's record carries each device's *public* key, labelled with the
  device, so any device can show what to add to `authorized_keys`, and
  Create SSH Key's install step installs all of them.
- Letting go is per device: removing a device's key from a host removes
  its public half from the record everywhere; it does not touch the other
  devices' keys. This is the one exception to "let go of one, let go of it
  everywhere", and the host page says which devices can log in.
- On a Mac, Cordis serves an agent socket for its Enclave keys and passes
  it to OpenSSH; on an iPhone russh signs through the Enclave directly.
- FIDO2 tokens (`sk-ecdsa`, `sk-ed25519`) are a later step on the same
  record shape.

## As built

- **The record is an authorization.** Remote Authorization already keeps,
  per host and synced in the library, a public key labelled with a
  device, put on the server over a terminal or kept for an administrator,
  and removed one device at a time. A device key is one of those, not a
  second list: Settings ▸ Identities ▸ a host ▸ Authorize Another Device ▸
  Install This Device's Key makes the Enclave key if there is none and
  installs it like any other device's. `Host::device_keys` is the keys a
  host's live authorizations let in.
- **The key.** `platform::device_key` makes a P-256 key in the Secure
  Enclave (private key usage plus user presence, this device only) and
  signs with it on a blocking thread, where the system shows Touch ID or
  the passcode. Dismissing that ends the login as declining a passphrase
  does. Its public half reaches OpenSSH form through
  `cordis_ssh::p256_public_key`.
- **The login.** `cordis_ssh::DeviceKey` is a key the caller holds and
  signs with (DER ECDSA), and `Connection::device_key` logs in through
  russh's external signer. `cordis_core::Credential::DeviceKey` carries
  it. A host that lets this device's key in is offered it first.
- **On a Mac it is the built-in client, not an agent.** OpenSSH cannot
  reach the Enclave, and a host with this device's key logs in with the
  built-in client, as one with a key kept in the keychain already does
  (`openssh::logs_in`). Pointing OpenSSH at an agent of ours would replace
  the person's own `IdentityAgent` (1Password, Secretive) for that host.
  An agent socket for the system `ssh` is a later step, once it can sit
  beside theirs. A small agent responder was written for it and taken out
  again, unused (spec §22).
- **Not yet:** FIDO2 keys. The key needs a team-signed build: an ad-hoc
  one is refused by the keychain and says so in a dialog. No suite touches
  the Enclave. The signing path is tested with a software key standing in
  for it (`cordis-ssh/tests/device_keys.rs`).

## Consequences

- A lost or wiped device loses its key; the other devices still log in.
- A new device cannot log in until its public key is installed on the
  server — the cost of the model, said on the host's page.
- The library format gains a list of device public keys per host; older
  builds ignore it and keep logging in with what they had.
