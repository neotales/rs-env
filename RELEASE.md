# Releasing

Publishing runs from `release.yml`. It is driven by a tag and it authenticates
with a short-lived crates.io token obtained over OIDC. There is no
`CARGO_REGISTRY_TOKEN` secret in this repository.

## The version rule

The tag is `v` plus the version in `Cargo.toml`. Tag `v0.3.1` publishes the
crate only if `Cargo.toml` says `version = "0.3.1"`. The `version` job fails the
run otherwise, so a tag can never publish a version that differs from what is in
the tree.

Follow the [later release procedure](#later-releases) before pushing any
publishing tag. A new crate's first version is uploaded by hand.

## First publish of a new crate

crates.io trusted publishing cannot create a brand-new crate. The OIDC exchange
needs a crate that exists and a trusted publisher configured on it, so a cold
start over OIDC is rejected by crates.io. Do not try to build one.

The first version of a new crate is `0.0.0-alpha.0`. Not `0.0.0-alpha.1` and
not `0.1.0`. The first upload is manual, and a manual upload needs a version
nothing else has claimed.

The first upload uses the shared `publish.sh` script from the parent library
directory. That script is not part of this crate.

1. Set `version = "0.0.0-alpha.0"` in `Cargo.toml`, commit it, and leave the
   working tree clean. Do not publish from a tree with uncommitted changes.
2. Run the script with the crate's directory:

   ```sh
   ../publish.sh .
   ```

   The script reads the token itself and passes it to `cargo` through the
   environment. Do not put a token on the command line, in the repository, or
   in shell history.
3. Add the trusted publisher on crates.io, in the crate's settings:
   owner `neotales`, repository name, workflow filename `release.yml`, and an
   empty environment. Leave the environment field empty. The `publish` job in
   `release.yml` does not set an environment, and crates.io compares the two
   fields: an environment name here that the job does not set, or the reverse,
   fails the token exchange and nothing else fails with it. If someone later
   sets an environment name on crates.io, the job must set that exact name.
4. Bump to the next version and let tags take over. Do not run `publish.sh`
   for this crate again.

The release run for that first version fails, because the version it would
publish is already uploaded. The tag is provenance for the first version, not
its publish trigger. Every later version publishes from its `v*` tag.

If the crate name is taken on crates.io by someone else, stop. A rename is a
different repository setup, not a flag.

Use `cargo package --list --locked` to see which files ship in the crate.

## Later releases

1. Bump the version in `Cargo.toml`, regenerate `Cargo.lock`, and run the
   [verification checks](AGENTS.md#verification) on the candidate. Commit the
   manifest and lockfile together.
2. Push the candidate commit and wait for green **hosted CI on that exact
   commit SHA**: Linux with all seven shell executables, plus the macOS and
   Windows lanes. Verify the run's SHA, not a branch badge or a run on a
   different commit. The tag workflow's smaller shell lane does not replace
   this check.
3. Create a local annotated tag at the verified SHA, for example
   `git tag -a v0.3.1 <verified-sha> -m "0.3.1"`. In a disposable detached
   checkout of the tag, confirm that `HEAD` is the verified SHA and the tree
   is clean. Run `TAG=v0.3.1 vjs .github/scripts/check-tag-version.vts` and
   `cargo publish --dry-run --locked` from that checkout.
4. After the detached-tag checks pass and the release owner gives the go-ahead,
   push only the annotated tag (`git push origin v0.3.1`). The tag workflow
   checks, dry-runs, then publishes with a token minted for that run.

Do not dispatch a manual run on a tag. Tags are reserved for releases.

After the manual first upload is done, switch the crate to Trusted Publishing
Only mode on crates.io. That rejects token publishes everywhere, so a token
cannot publish this crate later.

## What is not allowed

- `pull_request_target` and `workflow_run` are not used anywhere, and must not
  be added. Both can run untrusted code with publishing credentials in scope.
- No long-lived crates.io token in GitHub secrets for this workflow. The job
  reads `id-token: write` and nothing else.
- No publishing from a branch. The tag check exists so the artifact has a name.
- No republishing a version. crates.io rejects it. If a publish fails after the
  upload was accepted, bump the patch version and release again.

## Failure modes

| Symptom | Cause |
| --- | --- |
| `version` job: tag does not match `vX.Y.Z` | `Cargo.toml` version and the tag disagree. Delete the tag, fix, re-tag. |
| Publish job: OIDC exchange fails | The crate does not exist yet, or the trusted publisher does not match: wrong repository, wrong workflow filename, or an environment name that is set on one side and not the other. |
| Publish job: version already uploaded | The version was published before, usually by the manual first release. Bump the version. |
| Publish job: `cargo publish` rejects the token | Trusted Publishing Only mode is on and the crate has no trusted publisher configured. |
