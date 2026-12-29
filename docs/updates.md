# Ion updates

Ion checks the latest stable release on GitHub once a day. Switch this off or check manually in Settings. The request contains no GPU readings or profiles.

Choose **Update and restart** to install. If you see **Open Tuning**, end the active session and wait for restoration, or save your draft to a profile. **Reset → Opening settings** discards the draft. You can update without applying it.

Ion verifies the manifest with the embedded Ed25519 public key, checks the version, target, size and SHA-256 digest, then stages the update beside the executable. A helper checks the files again and waits for Ion to exit. If the new process exits before its first window is ready, the helper attempts to restore the previous version.

## Publishing

Push a higher stable package version on main with Cargo.lock updated. The [workflow](../.github/workflows/release.yml) tests and builds on Windows. A separate job signs the manifest and publishes the executable, checksum, manifest, signature and a portable ZIP with the same executable. Release notes can go in `docs/releases/vX.Y.Z.md`.

The signing secret stays in GitHub Actions as `ION_UPDATE_KEY`. Only the matching public key belongs in the repository. The setup script is for initial provisioning only. Never replace a deployed key without a migration plan. Manifest signing is separate from Windows Authenticode.
