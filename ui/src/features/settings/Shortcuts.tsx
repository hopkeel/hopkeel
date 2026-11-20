import { SHORTCUTS } from "../../app/shortcuts";

/** Settings › General › Keyboard shortcuts: every app shortcut, for both platforms (the palette shows this one's). */
export function Shortcuts() {
  return (
    <div>
      <h3 id="set-keys">Keyboard shortcuts</h3>
      <p className="set-note set-keys-note">The same hints appear in the palette, in menus and in button tooltips.</p>
      <table className="set-keys" aria-labelledby="set-keys">
        <thead>
          <tr>
            <th scope="col">Action</th>
            <th scope="col">Windows, Linux</th>
            <th scope="col">macOS</th>
          </tr>
        </thead>
        <tbody>
          {SHORTCUTS.map(([action, other, mac]) => (
            <tr key={action}>
              <th scope="row">{action}</th>
              <td>
                <kbd>{other}</kbd>
              </td>
              <td>
                <kbd>{mac}</kbd>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
