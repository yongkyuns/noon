#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export NOON_TEST_SOURCE_ROOT="$ROOT"
python3 - <<'PY'
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

source = Path(os.environ['NOON_TEST_SOURCE_ROOT'])
cargo = shutil.which('cargo')
if cargo is None:
    raise SystemExit('Cargo is required; common-entrypoint fixtures cannot be skipped')

def run(args, root, **kwargs):
    return subprocess.run(args, cwd=root, text=True, capture_output=True,
                          env=dict(os.environ, GIT_OPTIONAL_LOCKS='0'), **kwargs)

def git(root, *args):
    return run(['git', *args], root, check=True).stdout.strip()

with tempfile.TemporaryDirectory(prefix='noon architecture gate ') as directory:
    root = Path(directory) / 'repo'
    root.mkdir()
    (root / 'scripts').mkdir()
    names = ['check.sh', 'check-architecture.sh', 'layer-dependency-ratchet.sh',
             'layer_dependencies.py', 'architecture-ratchet.sh',
             'architecture_retired_models.py',
             'noon-core-module-ownership-ratchet.sh', 'renderer-host-boundary-ratchet.sh',
             'transient-presentation-ratchet.sh', 'active-perf-frontend-ratchet.sh']
    for name in names:
        shutil.copyfile(source / 'scripts' / name, root / 'scripts' / name)
    (root / '.gitignore').write_text('ignored/\n__pycache__/\n')
    (root / 'Cargo.toml').write_text('[workspace]\nmembers = ["crates/*"]\nresolver = "2"\n')
    for name in ['noon-core', 'noon-compile', 'noon-runtime', 'noon-render-wgpu', 'noon', 'noon-native', 'noon-web']:
        path = root / 'crates' / name
        (path / 'src').mkdir(parents=True)
        (path / 'src/lib.rs').write_text('')
        (path / 'Cargo.toml').write_text(f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"\n')
    # The clean fixture must obey the same ordinary core ownership as the repo.
    core = root / 'crates/noon-core/src'
    owners = ['animation', 'publication', 'reactive', 'resources', 'semantic_store']
    (core / 'lib.rs').write_text(''.join(f'mod {owner};\n' for owner in owners))
    for owner in owners:
        (core / f'{owner}.rs').write_text('')
    (root / 'crates/noon-core/src/semantic_store.rs').write_text('struct SemanticNodeId;\nimpl SemanticNodeId {}\nstruct SemanticStore;\n')
    clock = root / 'crates/noon/src/integration/playback_clock.rs'
    clock.parent.mkdir()
    clock.write_text('struct PlaybackClock;\n')

    # The common gate fixture must satisfy the transient-presentation architecture
    # contract now enforced by check-architecture.sh. These are structural source
    # probes only; architecture mode does not compile the fixture crates.
    (root / 'crates/noon-runtime/src/frame.rs').write_text('''
struct FrameChanges;
impl FrameChanges {
    pub fn presentation_redraw() -> Self { Self }
    pub const fn has_stable_changes(&self) -> bool { false }
}
''')
    (root / 'crates/noon-runtime/src/lib.rs').write_text('''
pub fn take_renderer_publication_with_followup_presentation_redraw() {
    let _changes = FrameChanges::presentation_redraw();
}
/// Consume derived spatial invalidation.
pub fn spatial() {}
''')
    (root / 'crates/noon/src/execution_session.rs').write_text('''
fn publish(self) { let _ = self.with_transient_presentations(&self.derived_display_objects); }
''')
    (root / 'crates/noon-runtime/src/renderer_publication.rs').write_text('''
pub struct DerivedDisplayObject {
    anchor_object_index: u32,
    occurrence_index: u32,
}
impl DerivedDisplayObject {}
pub const fn transient_presentations(&self) {}
pub fn with_transient_presentations(&self) {}
''')
    gpu = root / 'crates/noon-render-wgpu/src/gpu'
    gpu.mkdir()
    (gpu / 'retained_text.rs').write_text('''
fn prepare(changes: Changes) {
    let _stable = (changes.requires_presentation_redraw() && !changes.has_stable_changes())
        .then(FrameChanges::default);
}
pub fn encode_retained_with_transient_presentations(&self) {}
pub fn encode_retained_with_transient_presentations_and_overlay(&self) {
    self.encode_retained_derived_inner();
    self.encode_retained_inner();
}
pub fn encode_retained(&self) {}
''')
    (gpu / 'derived_display.rs').write_text('pub fn upload_transient() {}\n')
    (root / 'crates/noon-render-wgpu/src/render_order.rs').write_text('pub fn prepare_transient() {}\n')
    (root / 'crates/noon-native/src/lib.rs').write_text('''
fn draw(renderer: Renderer) { renderer.encode_retained_with_transient_presentations(); }
''')
    (root / 'crates/noon-web/src/execution_canvas.rs').write_text('''
fn draw(renderer: Renderer) { renderer.encode_retained_with_transient_presentations(); }
''')

    (root / 'web').mkdir()
    for name in ['perf-profile.js', 'scene-perf.js']:
        (root / 'web' / name).write_text('// clean\n')
    git(root, 'init', '-q', '-b', 'master')
    git(root, 'config', 'user.name', 'Architecture fixture')
    git(root, 'config', 'user.email', 'architecture@example.invalid')
    git(root, 'add', '.')
    git(root, '-c', 'commit.gpgSign=false', '-c', 'core.hooksPath=/dev/null', 'commit', '-qm', 'fixture')
    base = git(root, 'rev-parse', 'HEAD')
    git(root, 'update-ref', 'refs/remotes/origin/master', base)

    def gate(label, expected=0, contains='', args=('architecture', 'HEAD'), repo=root):
        index_path = Path(git(repo, 'rev-parse', '--path-format=absolute', '--git-path', 'index'))
        before_index = index_path.read_bytes()
        before_status = git(repo, 'status', '--porcelain=v1', '--untracked-files=all')
        started = time.perf_counter()
        result = run(['bash', str(repo / 'scripts/check.sh'), *args], repo.parent)
        elapsed = time.perf_counter() - started
        output = result.stdout + result.stderr
        assert result.returncode == expected, (label, result.returncode, output)
        assert contains in output, (label, contains, output)
        assert index_path.read_bytes() == before_index, (label, 'real index changed')
        assert git(repo, 'status', '--porcelain=v1', '--untracked-files=all') == before_status, (label, 'worktree changed')
        print(f'{label}: {elapsed:.3f}s (exit {result.returncode})', flush=True)

    gate('clean root commit; explicit HEAD', contains='architecture gate passed')
    gate('default origin/master', args=('architecture',), contains=f'base origin/master ({base})')
    gate('missing comparison base', 2, 'comparison base is unavailable', ('architecture', 'missing-base'))
    gate('bad mode', 2, 'unknown check mode', ('unknown',))
    gate('excess arguments', 2, 'Usage:', ('architecture', 'HEAD', 'unexpected'))
    git(root, 'update-ref', '-d', 'refs/remotes/origin/master')
    gate('missing default is not replaced with HEAD', 2, 'comparison base is unavailable', ('architecture',))
    git(root, 'update-ref', 'refs/remotes/origin/master', base)

    # Real violations through the public entrypoint, never substitutes for guards.
    cases = [
        ('layer alias', 'crates/noon-core/Cargo.toml', '\n[dependencies]\nengine = { package = "noon-runtime", path = "../noon-runtime", optional = true }\n', 'must not depend on noon-runtime'),
        ('core ownership', 'crates/noon-core/src/lib.rs', '\ninclude!("other.rs");\n', 'noon-core module ownership ratchet:'),
        ('renderer host', 'crates/noon-render-wgpu/src/new host.rs', 'use winit::event_loop;\n', 'renderer host-boundary ratchet failed'),
        ('transient host coupling', 'crates/noon-native/src/lib.rs', '\nfn legacy(renderer: Renderer) { renderer.encode_retained_with_derived(); }\n', 'regained derived-display host coupling'),
        ('performance frontend', 'web/perf-profile.js', '\nconst bad = demoSceneJson();\n', 'active perf frontend ratchet:'),
        ('crate-private export', 'crates/noon-web/src/lib.rs', 'pub use legacy::*;\n', 'ScenePlayer must remain crate-private'),
        ('migration growth', 'crates/noon-runtime/src/new.rs', 'struct SceneDocument;\n', 'architecture ratchet:'),
        ('identity authority', 'crates/noon-core/src/duplicate.rs', 'struct SemanticNodeId;\n', 'SemanticNodeId definition must exist exactly once'),
        ('structural consumer', 'crates/noon-web/src/consumer.rs', 'use crate::legacy::ScenePlayer;\n', 'retired ScenePlayer consumer'),
    ]
    for label, relative, addition, diagnostic in cases:
        path = root / relative
        original = path.read_bytes() if path.exists() else None
        for staged in (False, True):
            path.write_text((original.decode() if original else '') + addition)
            if staged:
                git(root, 'add', '--', relative)
            gate(label + (' staged' if staged else ' working tree'), 1, diagnostic)
            git(root, 'reset', '-q', 'HEAD', '--', relative)
            if original is None:
                path.unlink()
            else:
                path.write_bytes(original)

    # Exercise overlay delegation through the complete entrypoint as well as the
    # standalone ratchet. Keep the clean fixture valid; only each mutation fails.
    retained = gpu / 'retained_text.rs'
    original = retained.read_text()
    overlay_cases = [
        ('missing overlay entry', 'pub fn encode_retained_with_transient_presentations_and_overlay(', 'pub fn removed_overlay(', 'explicit overlay renderer entry point disappeared'),
        ('overlay transient bypass', 'self.encode_retained_derived_inner();', 'self.bypass_scene_encoding();', 'overlay entry bypasses shared transient scene encoding'),
        ('overlay mixed bypass', 'self.encode_retained_inner();', 'self.bypass_scene_encoding();', 'overlay entry bypasses shared mixed scene encoding'),
    ]
    for label, before, after, diagnostic in overlay_cases:
        assert original.count(before) == 1, (label, 'fixture mutation must match exactly once')
        for staged in (False, True):
            retained.write_text(original.replace(before, after))
            if staged:
                git(root, 'add', '--', str(retained.relative_to(root)))
            gate(label + (' staged' if staged else ' working tree'), 1, diagnostic)
            git(root, 'reset', '-q', 'HEAD', '--', str(retained.relative_to(root)))
            retained.write_text(original)
    gate('clean overlay fixture restored', contains='architecture gate passed')

    manifest = root / 'crates/noon-core/Cargo.toml'
    original = manifest.read_bytes()
    manifest.write_text('[broken\n')
    gate('malformed manifest fails closed', 2, 'cargo metadata failed')
    manifest.write_bytes(original)

    # Nonignored untracked declarations are structural input; ignored junk is not.
    ignored = root / 'ignored/junk.rs'
    ignored.parent.mkdir()
    ignored.write_text('struct SemanticNodeId;\n')
    gate('ignored junk excluded')
    git(root, 'add', '-f', 'ignored/junk.rs')
    gate('explicitly staged ignored source included', 1, 'SemanticNodeId definition must exist exactly once')
    git(root, 'reset', '-q', 'HEAD', '--', 'ignored/junk.rs')
    ignored.unlink()
    git(root, 'update-index', '--split-index')
    gate('split real index preserved')
    git(root, 'update-index', '--no-split-index')

    # A shallow checkout is fine with an available explicit base, never with an
    # unavailable ancestor. The gate itself must not fetch or choose another base.
    git(root, '-c', 'commit.gpgSign=false', '-c', 'core.hooksPath=/dev/null', 'commit', '--allow-empty', '-qm', 'second')
    shallow = Path(directory) / 'shallow'
    git(root, 'clone', '-q', '--depth=1', root.as_uri(), str(shallow))
    gate('shallow explicit HEAD', repo=shallow)
    gate('shallow missing ancestor', 2, 'comparison base is unavailable', ('architecture', base), repo=shallow)

print('common architecture gate self-test passed')
PY