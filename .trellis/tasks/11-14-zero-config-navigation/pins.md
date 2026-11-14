# Managed language-tool pins and download evidence

Downloads were saved only under `qa/results/language-tools/` in this worktree.
The real provisioning probe installs them only into its isolated temporary LOCALAPPDATA, then retains verified tools under ignored qa/results for semantic checks. No owner language-tool store is changed.

| Tool | Version | Official archive | SHA-256 | Bytes | Result |
| --- | --- | --- | --- | ---: | --- |
| rust-analyzer x64 Windows | 2026-11-02 / 0.3.3105 | `github.com/rust-lang/rust-analyzer/releases/download/2026-11-02/rust-analyzer-x86_64-pc-windows-msvc.zip` | `5450a3735c601f047dc9ca46a01add55c4ac7ef450ae5e710d249a26d65f5632` | 18,023,014 | Hash matched the existing QA tool manifest. |
| Temurin private Java x64 Windows (JDK archive) | 21.0.13+9 | `github.com/adoptium/temurin21-binaries/releases/download/jdk-21.0.13%2B9/OpenJDK21U-jdk_x64_windows_hotspot_21.0.13_9.zip` | `a4dbaa05fca4bd89d84584e58c459bd732efebb1722af80ab13c6516832004f9` | 205,421,281 | Official release API SHA-256 matched downloaded bytes. Compiler modules are required by Gradle’s import model. |
| Eclipse JDT LS | 1.58.0 / 202604151538 | `download.eclipse.org/jdtls/milestones/1.58.0/jdt-language-server-1.58.0-202604151538.tar.gz` | `2a5bbe55ec91b4325392050dc422cead3220a2459b3766be35e1fff45b4a50d9` | 51,482,806 | Hash matched Eclipse's adjacent `.sha256` file. |
| Lombok | 1.18.48 | `repo1.maven.org/maven2/org/projectlombok/lombok/1.18.48/lombok-1.18.48.jar` | `85477a4655ebb2c074a9099cfb749be454449fee564d4282610df1b85f7c508b` | 2,055,065 | Downloaded from Maven Central; its published SHA-1 was `6858f13541bab505384f07053c5a7b539bbfd3e3`. |

The pinned installer keeps the sources as HTTPS URLs and accepts the debug-only
`THREADTERM_QA_LANGUAGE_TOOLS_URL` only for literal `http://127.0.0.1:<port>/`
fixture paths. The QA server must serve the filenames shown above.

Read-only inspection of the downloaded JDT LS tarball confirmed its official
multi-directory root (`bin`, `config_win`, other platform configs, `features`,
and `plugins`). The installer therefore recognizes `plugins` plus `config_win`
at the extracted root rather than incorrectly requiring one top-level folder.

Java installation downloads private Java runtime/compiler, JDT LS, and Lombok as one verified bundle.
Offline Java installation requires the Java runtime/compiler ZIP, JDT LS TAR.GZ, and Lombok JAR; files are matched by their
pinned SHA-256 rather than picker order, and duplicate or unrelated files are
rejected before activation.

## Embedded Java local-content extension
- ThreadTerm local-content provider 1.0.0: SHA-256 `a80c79ebded9b9e9bf18413d285f145891200c416bc946a1aa57679d1b8625f4`. Fixed Java/OSGi source and reproducible `build.py` live in runtime/src/editor_navigation/java_sources. Build uses only the pinned JRE21 and ECJ contained in pinned JDT1.58.
- It preserves existing source attachments and otherwise delegates local FernFlower decompilation, without JDT’s lazy network source lookup. The zero-argument startup health command is required before Java becomes ready.

The earlier JRE-only ZIP (SHA256 2332c0b4cff6bed722da3567c91d5e47568bcba863fa4945d0a8d6fc76158628) was verified but is superseded. Gradle8 reports JAVA_COMPILER missing under that runtime even for import. The same-version private JDK archive includes the JRE and required compiler; no system Java installation is performed.

- Fixed Java8-compatible readability helper class (1886 bytes): SHA256 `7fbcd79e8a97cba80ac3fa72ded1420256e4a38bb4069dc4f6b939a7df2d6fc8`; readable source is next to the embedded class.
