#!/usr/bin/env bash
# Temporary (W12-WIN4): breaks what a new test guards, expects that test to fail, puts it back.
cd rust
status=0
break_and_expect_failure() {
  local name=$1 file=$2 expr=$3
  shift 3
  sed -i "$expr" "$file"
  if git diff --quiet -- "$file"; then echo "MUTATION $name: the sed changed nothing"; status=1; return; fi
  if "$@" > "$RUNNER_TEMP/mutation.log" 2>&1; then
    echo "MUTATION $name: the test still passes"; status=1
  elif grep -q 'could not compile' "$RUNNER_TEMP/mutation.log"; then
    echo "MUTATION $name: did not compile"; grep -E -A8 '^error' "$RUNNER_TEMP/mutation.log" | head -30; status=1
  elif ! grep -qE 'test result: FAILED|has overflowed its stack' "$RUNNER_TEMP/mutation.log"; then
    echo "MUTATION $name: no test failed by itself"; tail -25 "$RUNNER_TEMP/mutation.log"; status=1
  else
    echo "MUTATION $name: the test fails, as it should"
    grep -E 'panicked|FAILED|test result|overflowed' "$RUNNER_TEMP/mutation.log" | head -8
  fi
  git checkout -q -- "$file"
}
T=crates/sb-launcher/src/scripts/source_launcher/bindings/windows_text.rs
break_and_expect_failure launch8-unquoted-node "$T" 's/^"%NODE_EXE%" "%STRADA_SOURCE_LAUNCHER%"/%NODE_EXE% "%STRADA_SOURCE_LAUNCHER%"/' \
  cargo test -p sb-launcher --test launcher_test runs_the_generated_windows_wrappers
break_and_expect_failure launch9-syntax "$T" 's/^exit \$LASTEXITCODE/exit $LASTEXITCODE )/' \
  cargo test -p sb-launcher --test windows_scripts_test strada_ps1_and_the_generated
break_and_expect_failure launch10-no-check "$T" "s/{throw ('SHA-256 mismatch for '+\$zip)}/{}/" \
  cargo test -p sb-launcher --test windows_scripts_test the_cmd_download_verifies
P=crates/sb-providers/src/agents/review/codex_second_opinion.rs
break_and_expect_failure win1-streams "$P" 's/ChildEvent::Stderr(bytes) => output/ChildEvent::Stderr(bytes) if bytes.is_empty() => output/' \
  cargo test -p sb-providers --test windows_live_checker a_real_child
break_and_expect_failure win1-no-kill "$P" 's/child\.kill("SIGKILL");/let _ = \&child;/' \
  cargo test -p sb-providers --test windows_live_checker the_deadline
break_and_expect_failure win1-close-code "$P" 's/output\.borrow()\.run(status\.code, false)/output.borrow().run(status.code.map(|c| c \& 0xff), false)/' \
  cargo test -p sb-providers --test codex_spawn_live
break_and_expect_failure win1-stack crates/sb-proc/src/host/windows.rs 's/\.stack_size(1024 \* 1024)/.stack_size(64 * 1024)/' \
  cargo test -p sb-providers --test windows_live_checker the_deadline
G=crates/sb-extensions/src/skills/bundled/github_utils.rs
break_and_expect_failure win3-gh-cwd "$G" 's/exec("gh", &args, 15_000\.0, cwd)/exec("gh", \&args, 15_000.0, cwd.and(None))/' \
  cargo test -p sb-extensions --test w7_ext2_replay
break_and_expect_failure win3-df "crates/sb-extensions/src/skills/bundled/system_info.rs" 's/let args = \["-h"\.to_owned()/let args = ["-k".to_owned()/' \
  cargo test -p sb-extensions --test w7_ext2_replay
break_and_expect_failure win13-lost-bytes crates/sb-log/src/patient.rs '/cfg(not(unix))/,$ s/^        self\.0\.write(bytes)$/        self.0.write(\&bytes[..bytes.len().min(1000)]).map(|_| bytes.len())/' \
  cargo test -p sb-log --test patient_windows_test
break_and_expect_failure win2-commit crates/sb-codeintel/src/intelligence/framework/framework_extractor.rs 's/&\["rev-parse", "HEAD"\]/\&["rev-parse", "--short", "HEAD"]/' \
  cargo test -p sb-codeintel --test real_git_test
break_and_expect_failure win2-clone crates/sb-codeintel/src/intelligence/framework/framework_sync_pipeline.rs 's/rename(&clone_dir, &cache_dir)\.map_err(|e| e\.message)$/Ok(())/' \
  cargo test -p sb-codeintel --test git_fallback_test
F=crates/sb-codeintel/src/intelligence/framework/framework_files.rs
break_and_expect_failure win2-endless-link "$F" 's/Some(1921)/Some(0)/' \
  cargo test -p sb-codeintel --test replay_pipeline
break_and_expect_failure win2-linked-cache "$F" 's/=> node_fs::remove_file(path),/=> std::fs::remove_file(path),/' \
  cargo test -p sb-codeintel --test replay_pipeline
break_and_expect_failure win18-controls-slash crates/sb-acceptance/src/campaign/negative_controls.rs 's/let assets = path::join(&\[project_root, "Assets"\]);/let assets = format!("{project_root}\/Assets");/' \
  cargo test -p sb-acceptance --test replay_w6a checker_evidence
break_and_expect_failure win18-analysis-slash crates/sb-codeintel/src/intelligence/code_quality/analyze.rs 's/let relative = path::relative(project_path, file_path, cwd);/let relative = path::relative(project_path, file_path, cwd).replace(char::from(92), "\/");/' \
  cargo test -p sb-codeintel --test replay_fs
exit $status
