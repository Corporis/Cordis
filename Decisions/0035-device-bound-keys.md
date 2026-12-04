# 0035 — Device-bound keys

Status: proposed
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
Secure Enclave holds can log in without its private half reaching Tether.
On a Mac the login is OpenSSH's (0028), which reaches such a key through
an agent socket (`IdentityAgent`), as Secretive does.

## Decision (proposed)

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
- On a Mac, Tether serves an agent socket for its Enclave keys and passes
  it to OpenSSH; on an iPhone russh signs through the Enclave directly.
- FIDO2 tokens (`sk-ecdsa`, `sk-ed25519`) are a later step on the same
  record shape.

## Consequences

- A lost or wiped device loses its key; the other devices still log in.
- A new device cannot log in until its public key is installed on the
  server — the cost of the model, said on the host's page.
- The library format gains a list of device public keys per host; older
  builds ignore it and keep logging in with what they had.
