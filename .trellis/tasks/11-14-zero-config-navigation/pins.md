# Managed language-tool pins and download evidence

Downloads were saved only under `qa/results/language-tools/` in this worktree.
They were never extracted into `%LOCALAPPDATA%`, registered as product installs,
or started.

| Tool | Version | Official archive | SHA-256 | Bytes | Result |
| --- | --- | --- | --- | ---: | --- |
| rust-analyzer x64 Windows | 2026-11-02 / 0.3.3105 | `github.com/rust-lang/rust-analyzer/releases/download/2026-11-02/rust-analyzer-x86_64-pc-windows-msvc.zip` | `5450a3735c601f047dc9ca46a01add55c4ac7ef450ae5e710d249a26d65f5632` | 18,023,014 | Hash matched the existing QA tool manifest. |
| Temurin JRE x64 Windows | 21.0.13+9 | Adoptium API `v3/binary/version/jdk-21.0.13%2B9/windows/x64/jre/hotspot/normal/eclipse` | `2332c0b4cff6bed722da3567c91d5e47568bcba863fa4945d0a8d6fc76158628` | 49,106,397 | Hash matched Adoptium's checksum endpoint. |
| Eclipse JDT LS | 1.58.0 / 202604151538 | `download.eclipse.org/jdtls/milestones/1.58.0/jdt-language-server-1.58.0-202604151538.tar.gz` | `2abbe55ec91b4325392050dc422cead3220a2459b3766be35e1fff45b4a50d9` | 51,482,806 | Hash matched Eclipse's adjacent `.sha256` file. |
| Lombok | 1.18.48 | `repo1.maven.org/maven2/org/projectlombok/lombok/1.18.48/lombok-1.18.48.jar` | `85477a4655ebb2c074a9099cfb749be454449fee564d4282610df1b85f7c508b` | 2,055,065 | Downloaded from Maven Central; its published SHA-1 was `6858f13541bab505384f07053c5a7b539bbfd3e3`. |

The pinned installer keeps the sources as HTTPS URLs and accepts the debug-only
`THREADTERM_QA_LANGUAGE_TOOLS_URL` only for literal `http://127.0.0.1:<port>/`
fixture paths. The QA server must serve the filenames shown above.

Read-only inspection of the downloaded JDT LS tarball confirmed its official
multi-directory root (`bin`, `config_win`, other platform configs, `features`,
and `plugins`). The installer therefore recognizes `plugins` plus `config_win`
at the extracted root rather than incorrectly requiring one top-level folder.

Java installation downloads JRE, JDT LS, and Lombok as one verified bundle.
Offline Java installation requires all three archives; files are matched by their
pinned SHA-256 rather than picker order, and duplicate or unrelated files are
rejected before activation.
