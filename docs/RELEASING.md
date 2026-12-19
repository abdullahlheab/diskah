# Releasing a new version

1. Raise `version` in [`Cargo.toml`](../Cargo.toml) and run `cargo check`, which also updates
   `Cargo.lock`. Versions are three numbers, such as 0.3.0. Commit both files.

2. Tag that commit with the same version. The message becomes the release notes, which people reach
   from **What is new** in the app.

   ```powershell
   git tag -a v0.3.0 -m "Faster scans and a search box."
   ```

3. Push both.

   ```powershell
   git push origin main v0.3.0
   ```

GitHub then runs the [release workflow](../.github/workflows/release.yml). It runs all tests, builds
the installer, installs it on a fresh computer, updates an older version to it, uninstalls it, and
only then publishes it. From that moment **Check for updates** finds it.

If something fails, nothing is published. Fix it, delete the tag with
`git push --delete origin v0.3.0` and `git tag -d v0.3.0`, and start again from step 2.

To try the installer without publishing anything, start the workflow by hand on GitHub under
**Actions**, **Release**, **Run workflow**. The installer is attached to the finished run.
