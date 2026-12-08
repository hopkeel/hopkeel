import { Beta } from "../remote/Beta";
import { RemoteDesktop } from "../remote/RemoteDesktop";
import { useState, useSyncExternalStore } from "react";
import { setSetting, useSettings } from "../../state/tabs";
import { useUi } from "../../state/ui";
import { LocalTerminalSettings } from "../local/LocalTerminalSettings";
import { getTheme, onTheme, setTheme, type ThemeChoice } from "../../theme/theme";
import "./settings.css";
import { Extensions } from "./Extensions";
import { Security } from "./Security";
import { Backups } from "./Backups";
import { Vaults } from "./Vaults";
import { Devices } from "./Devices";
import { ResetSection } from "./ResetComputer";
import { Shortcuts } from "./Shortcuts";
import { TerminalInput } from "./TerminalInput";
import { Highlighting } from "./Highlighting";
import { TermThemePicker } from "./TermThemePicker";
import { TabsSetting } from "./TabsSetting";
import { Segmented } from "../../app/Segmented";
import { AboutUpdates } from "../updates/AboutUpdates";

const SECTIONS = [
  "General",
  "Security",
  "Backups",
  "Devices",
  "Extensions",
  "Vaults",
  "Remote desktop",
  "About",
] as const;
type Section = (typeof SECTIONS)[number];
const THEMES: readonly [ThemeChoice, string][] = [
  ["system", "System"],
  ["light", "Light"],
  ["dark", "Dark"],
];

/** Settings tool tab: General (startup, restored tabs, theme, terminal theme, local terminal, keyboard shortcuts), Security (passphrase), Extensions and About. */
export function Settings() {
  const [section, setSection] = useState<Section>("General");
  // Another view asked for a section (Local terminal, Change passphrase): show its page first (adjusted during render).
  const focus = useUi((s) => s.settingsFocus);
  const wanted = {
    local: "General",
    passphrase: "Security",
    security: "Security",
    extensions: "Extensions",
    vaults: "Vaults",
    devices: "Devices",
    regenerate: "Security",
    tabs: "General",
  } as const;
  const want = focus ? wanted[focus] : null;
  if (want && section !== want) setSection(want);
  return (
    <div className="settings">
      <nav aria-label="Settings sections" className="set-nav">
        {SECTIONS.map((s) => (
          <button
            key={s}
            className="set-nav-item"
            aria-current={section === s ? "page" : undefined}
            onClick={() => setSection(s)}
          >
            {s}
            {s === "Remote desktop" && <Beta />}
          </button>
        ))}
      </nav>
      {section === "General" ? (
        <General />
      ) : section === "Security" ? (
        <Security />
      ) : section === "Backups" ? (
        <Backups />
      ) : section === "Extensions" ? (
        <Extensions />
      ) : section === "Vaults" ? (
        <Vaults />
      ) : section === "Devices" ? (
        <Devices />
      ) : section === "Remote desktop" ? (
        <RemoteDesktop />
      ) : (
        <About />
      )}
    </div>
  );
}

function General() {
  const restore = useSettings((s) => s.restoreTabs);
  const mode = useSettings((s) => s.connectRestored);
  const titles = useSettings((s) => s.programTitles);
  const detectOs = useSettings((s) => s.detectOs);
  const autoReconnect = useSettings((s) => s.autoReconnect);
  const theme = useSyncExternalStore(onTheme, getTheme);
  return (
    <section aria-label="General settings" className="set-page">
      <h2>General</h2>
      <div>
        <h3>Startup</h3>
        <div className="set-row">
          <div className="set-text">
            <span className="set-label">Restore open tabs on launch</span>
            <span className="set-note">
              Reopens the tabs you had open when Hopkeel closed. Pinned tabs always reopen, even when this is off.
            </span>
          </div>
          <button
            className="set-switch"
            role="switch"
            aria-checked={restore}
            aria-label="Restore open tabs on launch"
            onClick={() => setSetting({ restoreTabs: !restore })}
          />
        </div>
        <div className="set-row set-row-top">
          <div className="set-text set-text-wide">
            <span className="set-label" id="set-connect">
              Connect restored tabs
            </span>
            <div role="radiogroup" aria-labelledby="set-connect" className="set-radios">
              <Radio
                checked={mode === "lazy"}
                onChange={() => setSetting({ connectRestored: "lazy" })}
                label="When I open the tab"
                note="Recommended. Nothing connects until you select it."
              />
              <Radio
                checked={mode === "eager"}
                onChange={() => setSetting({ connectRestored: "eager" })}
                label="All at once after unlock"
                note="Every restored tab connects right after you unlock."
              />
            </div>
          </div>
          <span />
        </div>
      </div>
      <div>
        <h3>Appearance</h3>
        <div className="set-row">
          <span className="set-label">Theme</span>
          <Segmented
            mode="pressed"
            aria-label="Theme"
            options={THEMES.map(([value, label]) => ({ value, label }))}
            value={theme}
            onChange={setTheme}
          />
        </div>
        <TabsSetting />
      </div>
      <div>
        <h3>Terminal</h3>
        <div className="set-row set-row-top set-row-wide">
          <div className="set-text">
            <span className="set-label" id="set-term-theme">
              Terminal theme
            </span>
            <span className="set-note">
              Default for every terminal. A host or folder can still set its own in its terminal settings.
            </span>
          </div>
          <TermThemePicker labelledBy="set-term-theme" />
        </div>
        <div className="set-row">
          <div className="set-text">
            <span className="set-label">Show program titles in tabs</span>
            <span className="set-note">
              Adds what is running, such as vim or htop, after the host name. Titles are never saved with your tabs.
            </span>
          </div>
          <button
            className="set-switch"
            role="switch"
            aria-checked={titles}
            aria-label="Show program titles in tabs"
            onClick={() => setSetting({ programTitles: !titles })}
          />
        </div>
        <div className="set-row">
          <div className="set-text">
            <span className="set-label">Detect the remote OS</span>
            <span className="set-note">
              Runs a read-only command (<code>cat /etc/os-release; uname -srm</code>) once per connection. Turn off for
              hosts with forced commands or strict auditing.
            </span>
          </div>
          <button
            className="set-switch"
            role="switch"
            aria-checked={detectOs}
            aria-label="Detect the remote OS"
            onClick={() => setSetting({ detectOs: !detectOs })}
          />
        </div>
        <div className="set-row">
          <div className="set-text">
            <span className="set-label">Reconnect automatically</span>
            <span className="set-note">
              When a connection drops, try again after 2 s, 4 s, 8 s, 16 s and 30 s (twice), then stop. Never after you
              exit, close the tab or lock, or when the login or host key is refused.
            </span>
          </div>
          <button
            className="set-switch"
            role="switch"
            aria-checked={autoReconnect}
            aria-label="Reconnect automatically"
            onClick={() => setSetting({ autoReconnect: !autoReconnect })}
          />
        </div>
        <TerminalInput />
      </div>
      <Highlighting />
      <LocalTerminalSettings />
      <Shortcuts />
      <p className="set-foot">
        These settings are kept on this device only. Your open tabs are never written to the vault, and no passwords are
        stored with them.
      </p>
      <ResetSection />
    </section>
  );
}

function Radio(p: { checked: boolean; onChange: () => void; label: string; note: string }) {
  return (
    <label className="set-radio">
      <input type="radio" name="connect-restored" checked={p.checked} onChange={p.onChange} />
      <span>
        {p.label}
        <br />
        <span className="set-note">{p.note}</span>
      </span>
    </label>
  );
}

function About() {
  return (
    <section aria-label="About Hopkeel" className="set-page">
      <h2>About Hopkeel</h2>
      <AboutUpdates />
      <dl className="set-about">
        <dt>Licence</dt>
        <dd>Apache-2.0</dd>
      </dl>
      <section aria-labelledby="set-inc">
        <h3 id="set-inc">Includes</h3>
        <ul className="set-inc" aria-labelledby="set-inc">
          <li>
            <span className="set-label">Apache Guacamole</span>
            <span className="set-note">guacamole-common-js 1.6.0 · Apache License 2.0</span>
            <span className="set-note">
              Copyright 2020 The Apache Software Foundation. This product includes software developed at The Apache
              Software Foundation (https://www.apache.org/).
            </span>
          </li>
        </ul>
      </section>
    </section>
  );
}
