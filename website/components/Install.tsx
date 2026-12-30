import {
  ANDROID_APK,
  ANDROID_URL,
  BUNDLE_STEPS,
  INSTALL_COMMAND,
  INSTALL_OPTIONS,
  INSTALLER_SOURCE_URL,
  LATEST_RELEASE_URL,
  SH_URL,
  SOURCE_STEPS,
  TARBALL,
  TARBALL_URL,
  WGET_COMMAND,
  WINDOWS_COMMAND,
  WINDOWS_EXE,
  WINDOWS_EXE_URL,
  WINDOWS_URL,
} from "@/lib/config";
import InstallCommand from "./InstallCommand";
import InstallTabs from "./InstallTabs";
import styles from "./Install.module.css";

const prebuiltDistros = ["Ubuntu 22.04+", "Debian 12+", "Fedora 36+", "Arch", "openSUSE"];
const sourceDistros = ["Alpine (musl)"];

const oneLinerHint = (
  <>
    Installs what is missing, verifies the download. Run again to update. <a href={INSTALLER_SOURCE_URL}>Read the script</a>
  </>
);

export default function Install() {
  return (
    <section id="install" className={styles.section} aria-labelledby="install-title">
      <div className={styles.inner}>
        <div className={styles.left}>
          <span className="eyebrow">Install</span>
          <h2 id="install-title" className="section-title">
            Linux, Windows, and Android.
          </h2>

          <div className={styles.platformHead}>
            <h3>Linux</h3>
            <span>GUI, tray, and CLI</span>
          </div>

          <InstallTabs
            tabs={[
              { id: "curl", label: "curl", badge: "Recommended", hint: oneLinerHint, lines: [INSTALL_COMMAND], options: INSTALL_OPTIONS },
              { id: "wget", label: "wget", hint: oneLinerHint, lines: [WGET_COMMAND], options: INSTALL_OPTIONS },
              {
                id: "bundle",
                label: "By hand",
                hint: (
                  <>
                    <a href={TARBALL_URL}>{TARBALL}</a>, checked and installed. x86-64, glibc 2.35+.
                  </>
                ),
                lines: BUNDLE_STEPS,
              },
              {
                id: "source",
                label: "From source",
                hint: <>Needs python3 with venv and tkinter. Builds Rune if Cargo is installed.</>,
                lines: SOURCE_STEPS,
              },
            ]}
            optionsExample={`curl -fsSL ${SH_URL} | sh -s -- --uninstall`}
          />

          <div className={styles.linuxMeta}>
            <ul className={styles.chips} aria-label="Supported Linux distributions">
              {prebuiltDistros.map((d) => (
                <li key={d}>{d}</li>
              ))}
              {sourceDistros.map((d) => (
                <li key={d} className={styles.chipNote}>
                  {d}
                </li>
              ))}
            </ul>
            <p className={styles.metaNote}>
              Pre-built bundle needs x86-64 and glibc 2.35+. Alpine (musl), ARM, and older releases build from source automatically.
              The routing watcher uses systemd; without systemd (for example default Alpine), run <code>intermux teardown-idle</code> by hand.
            </p>
          </div>
        </div>

        <aside className={styles.right} aria-label="Windows and Android downloads">
          <div className={styles.card}>
            <h3>Windows</h3>
            <p className={styles.platformReq}>Windows 10 or 11, 64-bit.</p>
            <div className={styles.winCmd}>
              <InstallCommand
                command={WINDOWS_COMMAND}
                label="Copy Windows install command"
                prompt="PS>"
                wrap
              />
            </div>
            <p>
              Or download <a href={WINDOWS_EXE_URL} className={styles.link}>{WINDOWS_EXE}</a> directly (single file, no installer needed).
              It is not code-signed yet, so SmartScreen warns: choose <strong>More info</strong>, then <strong>Run anyway</strong>.
            </p>
            <a href={WINDOWS_URL} className={styles.link}>
              Windows source and multi-user notes →
            </a>
          </div>

          <div className={styles.card}>
            <h3>Android</h3>
            <p className={styles.platformReq}>Android 10 or newer, 64-bit ARM (arm64-v8a). No root.</p>
            <p>
              Download <code>{ANDROID_APK}</code> and its <code>.sha256</code> file from the latest release, check the checksum, and open the APK on your phone.
              Android will ask you to allow installing from your browser or file manager.
            </p>
            <div className={styles.cardLinks}>
              <a href={LATEST_RELEASE_URL} className={styles.link}>
                Get the APK on GitHub Releases →
              </a>
              <a href={ANDROID_URL} className={styles.link}>
                Android permissions and source notes →
              </a>
            </div>
          </div>
        </aside>
      </div>
    </section>
  );
}
