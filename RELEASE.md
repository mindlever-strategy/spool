# Windows release checklist

Build from a clean checkout of the exact reviewed commit. Keep the current live library offline during recovery tests and use an independent Windows account.

## Before inviting external users

- [ ] Require passing Windows checks, review dependency advisories and confirm the package includes both executables.
- [ ] Sign the helper and desktop app before bundling, then sign the installer. Verify publisher and timestamp against the expected certificate. Keep keys outside the repository. Publish the final SHA-256 digest and unique version with release notes.
- [ ] On a clean Windows x64 machine with no development tools, test install, first run, WebView2 bootstrap, local capture, offline search and optional model download.
- [ ] Pair separate Claude and Codex connections to a synthetic project. Check tool discovery, denied and approved edits, latest value in a fresh session, read-only access, revocation during an open connection and blocked cross-project reads.
- [ ] Test restart, sign-in, client reconnect, uninstallation and upgrade from the personal trial. Check old clients must re-pair.
- [ ] Test recovery of the database, images, settings and versions. Verify backup integrity and revoke restored connections before testing. Record the outcome. A database-only migration backup does not include image files.
- [ ] Review local data protection, recovery UI, privacy disclosures, distribution terms, dependency notices, support channel and rollback plan. Obtain owner approval before distributing.

## Recovery rehearsal

With the tray app closed, save a separate copy of the entire data folder including images and any SQLite sidecar files. Do not overwrite the original. On an isolated profile, restore the copy with the same binary version, keep AI access and tagging disabled, and compare known fixture contents, image files, counts and search results. Never downgrade against an upgraded database. To roll back, use the prior binary with its matching pre-upgrade snapshot. Windows credentials are separate from the data folder.

## Package verification

From the app folder, run the following after building. The first command explicitly allows local unsigned candidates. The second is the release gate. It fails closed if a signature, timestamp or publisher thumbprint is missing or mismatched. The signing certificate and timestamping service must be provisioned separately. A passing check alone does not publish anything.

```powershell
./scripts/verify-installer.ps1 -AllowUnsignedCandidate
./scripts/verify-installer.ps1 -PublisherThumbprint $env:RECALLOS_PUBLISHER_THUMBPRINT
```
