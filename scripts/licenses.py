"""Prints LICENSE.md, NOTICE, and the licence texts of everything linked into naia-wake-cli. Called by
scripts/build-cli.sh.

  python3 scripts/licenses.py TARGET...
"""
import json
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
APACHE = ROOT / 'LICENSES/Apache-2.0.txt'


def run(*command):
    return subprocess.check_output(command, cwd=ROOT, text=True)


def linked(target):
    """Third-party packages that end up in the program, without build and test dependencies."""
    meta = json.loads(run('cargo', 'metadata', '--format-version', '1', '--locked', '--filter-platform', target))
    packages = {p['id']: p for p in meta['packages']}
    nodes = {n['id']: n for n in meta['resolve']['nodes']}
    seen, todo = set(), [i for i, p in packages.items() if p['name'] == 'naia-wake-cli']
    while todo:
        i = todo.pop()
        if i not in seen:
            seen.add(i)
            todo += [d['pkg'] for d in nodes[i]['deps'] if any(k['kind'] is None for k in d['dep_kinds'])]
    return {i: packages[i] for i in seen if packages[i]['source']}


def license_files(package):
    folder = pathlib.Path(package['manifest_path']).parent
    names = ('LICEN', 'COPYING', 'NOTICE')
    files = [f for f in sorted(folder.iterdir()) if f.is_file() and f.name.upper().startswith(names)]
    if files:
        return files
    # Some packages keep their licence text only in their source repository.
    if 'Apache-2.0' in package['license']:
        return [APACHE]
    if package['repository'] == 'https://github.com/madsmtm/objc2' and package['license'] == 'MIT':
        return [ROOT / 'crates/naia-wake-cli/LICENSE-objc2.txt']
    sys.exit(f"{package['name']} {package['version']} ({package['license']}) does not include a licence file")


def main(targets):
    # Identical texts are printed only once.
    texts = {APACHE.read_text().strip(): ['Listener model and Kaldi algorithms, see NOTICE above (Apache-2.0)']}
    add = lambda path, name: texts.setdefault(path.read_text().strip(), []).append(name)
    packages = {i: p for t in targets for i, p in linked(t).items()}
    for p in sorted(packages.values(), key=lambda p: (p['name'], p['version'])):
        for f in license_files(p):
            add(f, f"{p['name']} {p['version']} ({p['license']})")
    rust = pathlib.Path(run('rustc', '--print', 'sysroot').strip()) / 'share/doc/rust/licenses/MIT.txt'
    add(rust, 'Rust standard library (Apache-2.0 OR MIT), https://thanks.rust-lang.org')
    add(ROOT / 'LICENSES/musl.txt', 'musl libc, only in the Linux programs (MIT)')

    print((ROOT / 'LICENSE.md').read_text())
    print('=' * 80)
    print((ROOT / 'NOTICE').read_text())
    for text, names in texts.items():
        print('=' * 80, *names, '-' * 80, text, '', sep='\n')


if __name__ == '__main__':
    main(sys.argv[1:])
