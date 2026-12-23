// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Switch, Select and useKeptState of DeckyKit-RS in real React, whose order of updates, effects and unmounts their own
// tests only imitate. Steam's parts are stand-ins: the ToggleField moves by itself and follows `checked` only when that
// changes; the Quick Access menu's document is hidden while a dropdown's menu or a dialog is open.
import { cleanup, render } from "@testing-library/react";
import { useEffect } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const steam: any = vi.hoisted(() => ({}));
vi.mock("@decky/ui", async () => {
  const { Component } = await import("react");
  class ToggleField extends Component<any, any> {
    state = { on: this.props.checked };
    componentDidUpdate(old: any) { if (old.checked !== this.props.checked) this.setState({ on: this.props.checked }); }
    render() {
      // Outside React's own events, where React joins updates of the same moment: the harder case for Switch.
      steam.press = () => {
        this.setState({ on: !this.state.on });
        this.props.onChange(!this.state.on)?.catch?.(() => {});
      };
      return <button role="switch" aria-checked={this.state.on} />;
    }
  }
  const DropdownItem = (p: any) => <button id="dropdown" onClick={() => p.onMenuWillOpen(() => { steam.choose = p.onChange; })} />;
  const Pass = (p: any) => <div>{p.children}</div>;
  return { ToggleField, DropdownItem, ButtonItem: Pass, ConfirmModal: Pass, ErrorBoundary: Pass, Field: Pass, Focusable: Pass,
    PanelSection: Pass, PanelSectionRow: Pass, Spinner: Pass, showModal: (dialog: any) => { steam.dialog = dialog; } };
});
import { confirmAction, openWindow, Select, Switch, useKeptState } from "@rayek/deckykit/frontend/ui";

let hidden = false;
const turn = (now: boolean) => { hidden = now; document.dispatchEvent(new Event("visibilitychange")); };
const wait = (ms: number) => new Promise(resolve => setTimeout(resolve, ms));
beforeEach(() => {
  hidden = false;
  onStart = () => {};
  vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", false);  // act() would commit updates that React joins on the device
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

it.each([
  ["at once", async () => {}],
  ["in a microtask", async () => { await null; }],
  ["after 1 ms", () => wait(1)],
  ["after 30 ms", () => wait(30)],
  ["with an error", async () => { throw new Error("refused"); }],
])("a Switch refused %s goes back", async (_when, onChange) => {
  const { getByRole } = render(<Switch label="Mute" checked={false} onChange={onChange} />);
  await wait(20);
  steam.press();
  await wait(80);
  expect(getByRole("switch").getAttribute("aria-checked")).toBe("false");
});

let setPage: (page: string) => void, setNote: (note: string) => void, onStart = () => {};
const Note = () => {
  const [note, set] = useKeptState("note", "");
  setNote = set;
  useEffect(() => onStart(), []);
  return <i>{note}</i>;
};
function Panel() {
  const [page, set] = useKeptState("page", "main");
  setPage = set;
  return <><p>{page}</p>{page === "sound" && <>
    <Select label="Output" rgOptions={[]} selectedOption={1} />
    <Select label="Rate" rgOptions={[]} selectedOption={1} />
    <Note />
  </>}</>;
}
const open = async () => {
  const { container, unmount } = render(<Panel />);
  await wait(20);
  turn(false);
  return { page: () => container.querySelector("p")!.textContent, dropdown: () => container.querySelector<HTMLElement>("#dropdown")!,
    /** Steam hides the Quick Access menu and Decky unmounts the panel, in either order. */
    hide: (unmountFirst = false) => { if (!unmountFirst) turn(true); unmount(); turn(true); } };
};

it.each([[false], [true]])("a dropdown's menu leaves the page open and the focus on the dropdown; the next opening starts anew (unmounted first: %s)", async unmountFirst => {
  let panel = await open();
  setPage("sound"); await wait(20);
  panel.dropdown().click(); await wait(20);
  panel.hide(unmountFirst);
  panel = await open();
  expect(panel.page()).toBe("sound");
  expect(document.activeElement).toBe(panel.dropdown());
  panel.hide();
  panel = await open();
  expect(panel.page()).toBe("main");
});

it("alwaysRender: a page left soon after its menu opens again without the focus on the dropdown", async () => {
  const panel = await open();
  setPage("sound"); await wait(20);
  panel.dropdown().click(); await wait(20);
  turn(true); await wait(20);
  turn(false);
  setPage("main"); await wait(20);
  setPage("sound"); await wait(20);
  expect(document.activeElement).toBe(document.body);
});

it("a page opened by the choice: going back later does not move the focus to the dropdown", async () => {
  let panel = await open();
  setPage("sound"); await wait(20);
  panel.dropdown().click(); await wait(20);
  panel.hide();
  setPage("done");
  panel = await open();
  expect(panel.page()).toBe("done");
  setPage("sound"); await wait(20);
  expect(document.activeElement).toBe(document.body);
});

it("the focus goes to the dropdown opened last, not to one cancelled before the panel was gone", async () => {
  let panel = await open();
  setPage("sound"); await wait(20);
  document.querySelectorAll<HTMLElement>("#dropdown")[1].click(); await wait(20);
  panel.dropdown().click(); await wait(20);
  panel.hide();
  panel = await open();
  expect(document.activeElement).toBe(panel.dropdown());
});

it("an answer after its page was left and opened again reaches that page; a panel opened afresh ignores it", async () => {
  let panel = await open();
  setPage("sound"); await wait(20);
  const late = setNote;
  setPage("main"); await wait(20);
  setPage("sound"); await wait(20);
  late("failed"); await wait(20);
  expect(document.querySelector("i")!.textContent).toBe("failed");
  panel.hide();
  panel = await open();
  setPage("sound"); await wait(20);
  late("failed"); await wait(20);
  expect(document.querySelector("i")!.textContent).toBe("");
});

it("a page set by a part that starts with the returned panel wins", async () => {
  let panel = await open();
  setPage("sound"); await wait(20);
  panel.dropdown().click(); await wait(20);
  panel.hide();
  onStart = () => setPage("done");
  panel = await open();
  expect(panel.page()).toBe("done");
});

it.each([["used", true], ["only drawn", false]])("a dropdown %s in a window leaves the panel's page open", async (_how, used) => {
  let panel = await open();
  setPage("sound"); await wait(20);
  openWindow("Editor", () => <Select label="Mode" rgOptions={[]} selectedOption={1} />);
  panel.hide();
  const editor = render(steam.dialog);
  await wait(20);
  const later = Date.now() + 20_000;
  if (used) {
    editor.container.querySelector<HTMLElement>("#dropdown")!.click();
    confirmAction("Discard?", "Text.", "Discard", () => {});
    steam.dialog.props.onOK();
  }
  const now = vi.spyOn(Date, "now").mockImplementation(() => later);
  editor.unmount(); await wait(20);
  panel = await open();
  expect(panel.page()).toBe("sound");
  now.mockRestore();
});

it("a dialog leaves the page open, and a page its action sets wins, also once the panel is back", async () => {
  let panel = await open();
  setPage("sound"); await wait(20);
  confirmAction("Reset?", "Text.", "Reset", () => {});
  panel.hide();
  steam.dialog.props.onCancel();
  panel = await open();
  expect(panel.page()).toBe("sound");
  const setFromGone = setPage;
  confirmAction("Reset?", "Text.", "Reset", () => setFromGone("done"));
  panel.hide();
  steam.dialog.props.onOK();
  panel = await open();
  expect(panel.page()).toBe("done");
  setFromGone("later"); await wait(20);
  expect(panel.page()).toBe("later");
  turn(true); panel.hide();
  await wait(20);
  panel = await open();
  setFromGone("too late"); await wait(20);
  expect(panel.page()).toBe("main");
});

it("a Switch whose panel goes during the change ends quietly", async () => {
  const errors = vi.spyOn(console, "error");
  const { unmount } = render(<Switch label="Mute" checked={false} onChange={async () => {}} />);
  await wait(20);
  steam.press();
  unmount();
  await wait(30);
  expect(errors).not.toHaveBeenCalled();
});
