"""Build the fixed provider with the pinned JRE + JDT ECJ; no system JDK needed.
Usage: python build.py <absolute-java.exe> <absolute-jdtls-directory>
"""
from pathlib import Path
import hashlib
import subprocess
import sys
import tempfile
import zipfile

root = Path(__file__).resolve().parent
java, jdt = map(Path, sys.argv[1:])
assert java.is_absolute() and java.is_file()
assert jdt.is_absolute() and jdt.is_dir()
plugins = sorted((jdt / 'plugins').glob('*.jar'))
compiler = next(p for p in plugins if p.name.startswith('org.eclipse.jdt.core.compiler.batch_'))
# Fresh output avoids deleting or consuming any pre-existing classes.
with tempfile.TemporaryDirectory(prefix='.build-', dir=root) as output:
    subprocess.run([str(java), '-Xmx256m', '-jar', str(compiler), '-21', '-proc:none',
                    '-cp', ';'.join(map(str, plugins)), '-d', output,
                    *map(str, sorted((root / 'src').rglob('*.java')))], check=True)
    entries = {'META-INF/MANIFEST.MF': (root / 'META-INF/MANIFEST.MF').read_text(encoding='utf-8').replace('\r\n', '\n').rstrip().replace('\n', '\r\n').encode() + b'\r\n\r\n',
               'plugin.xml': (root / 'plugin.xml').read_text(encoding='utf-8').replace('\r\n', '\n').encode('utf-8')}
    entries.update({p.relative_to(output).as_posix(): p.read_bytes() for p in Path(output).rglob('*.class')})
    target = root / 'threadterm-local-content.jar'
    with zipfile.ZipFile(target, 'w', compression=zipfile.ZIP_STORED) as archive:
        for name, data in sorted(entries.items()):
            info = zipfile.ZipInfo(name, (1980, 1, 1, 0, 0, 0))
            info.external_attr = 0o100644 << 16
            archive.writestr(info, data)
    print(hashlib.sha256(target.read_bytes()).hexdigest(), target.name)
