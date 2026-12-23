// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { DialogBody, DialogButton, DialogFooter, DropdownItem, Focusable,
  PanelSection, PanelSectionRow, showModal, ShowModalResult, SliderField, ToggleField } from "@decky/ui";
import { version as built } from "../package.json";
import { AboutPage, UpdateController, UpdateSection, UpdateBanner } from "@rayek/deckykit/frontend/about";
import { Controller } from "./controller";
import { CurveDialog } from "@rayek/deckykit/frontend/curve";
import { CurveGraph } from "./editor";
import { bandHz, pairs, setFiveBands, shown, useFiveBands, withBand, withPairGain } from "./pairs";
import { cloneEQ, db, formatHz, limits, Output } from "./types";
import { boostNote, FileUI, GainSlider, iconPaths, nameError, NameModal, Page,
  phases, POLL_MS, presetOptions, Redraw, Run, Section, styles, titles, Toggle } from "./shared";
import { ActionButton, colors, confirmAction, detailsRows, infoRow, openWindow, PageHeader, PageShell, SectionLink, staleNote, statusPlaceholder } from "@rayek/deckykit/frontend/ui";

const FORGET = "Its own sound settings are deleted. The game uses your everyday sound again.";
/** Under every Save of a preset of yours while a game's own sound is edited. */
const SAVE_REACHES = "Save changes the preset for everything that uses it.";

function MainPage({ page, open, focus }: { page: Page; open(section: Section): void; focus: Section | null }) {
  const { snapshot: { state, audio, presets, dirty, version, game }, locked, change, select, controller } = page;
  const own = !!game && state.scope === game.appid;
  const saved = game ? state.games[game.appid] : undefined;
  const eq = state.working;
  const adjusted = eq.bands.filter((_, i) => shown(eq, i).gain !== 0).length;
  const output = audio.outputs.find(o => o.name === state.target)?.description || (state.target ? "Disconnected output" : "No output chosen");
  const level = state.enabled && Math.abs(audio.effective_preamp) > 0.05 ? ` · level ${db(audio.effective_preamp)}` : "";
  const games = Object.keys(state.games).length;
  return <>
    <PanelSection>
      <PanelSectionRow><ToggleField key={page.resets.enable} label="Enable EQ" checked={state.enabled}
        disabled={locked || (!audio.supported && !state.enabled)} onChange={enabled => page.run("enable", { enabled }, "enable")} /></PanelSectionRow>
      <PanelSectionRow><SliderField label="Volume boost" value={state.boost} min={limits.boost[0]} max={limits.boost[1]}
        step={0.5} resetValue={0} showValue valueSuffix=" dB" disabled={locked}
        description={boostNote(state)}
        onChange={boost => controller.edit(cloneEQ(eq), boost)} /></PanelSectionRow>
      {game && <PanelSectionRow><ToggleField key={page.resets.own} label={`Own sound for ${game.name}`} checked={own} disabled={locked}
        description={own ? "Sound changes apply to this game only. The preset library is shared."
          : saved?.off ? "This game uses your everyday sound. Its own is kept for when you turn this on."
            : saved ? "Its saved sound could not be applied. Turn on to try again." : "This game uses your everyday sound."}
        onChange={enabled => page.run("own_sound", { enabled, appid: game.appid }, "own")} /></PanelSectionRow>}
      <PanelSectionRow><DropdownItem key={page.resets.preset} label="Preset" layout="below" childrenContainerWidth="max"
        rgOptions={presetOptions(presets)}
        selectedOption={state.selected} disabled={locked} onChange={option => select(option.data)} /></PanelSectionRow>
      <PanelSectionRow>{page.graph}</PanelSectionRow>
    </PanelSection>
    <PanelSection title="Tone">
      <GainSlider label={`Bass · below ${formatHz(limits.bass_frequency)}`} value={eq.bass} disabled={locked}
        range={limits.tone_gain as [number, number]} onChange={bass => change({ bass })} />
      <GainSlider label={`Treble · above ${formatHz(limits.treble_frequency)}`} value={eq.treble} disabled={locked}
        range={limits.tone_gain as [number, number]} onChange={treble => change({ treble })} />
      <PanelSectionRow><SliderField label="Stereo width" value={Math.round(eq.width * 100)}
        min={limits.width[0] * 100} max={limits.width[1] * 100} step={5} resetValue={100} showValue valueSuffix="%"
        description={eq.width < 1 ? "0% is mono." : undefined}
        disabled={locked} onChange={percent => change({ width: percent / 100 })} /></PanelSectionRow>
    </PanelSection>
    {/* Below the sliders that make the sound edited: appearing mid-drag must not move the slider being dragged. */}
    {dirty && <PanelSection title={own ? "Kept for this game" : "Unsaved changes"}>
      <PanelSectionRow><ActionButton disabled={locked} onClick={page.save}
        description={own && !page.preset.factory ? SAVE_REACHES : undefined}>{page.preset.factory ? "Save as new…" : "Save"}</ActionButton></PanelSectionRow>
      <PanelSectionRow><ActionButton disabled={locked} onClick={page.discard}>Discard</ActionButton></PanelSectionRow>
    </PanelSection>}
    <PanelSection title="More">
      <SectionLink title={titles.bands} icon={iconPaths.bands} focus={focus === "bands"} onOpen={() => open("bands")}
        description={`${adjusted ? `${adjusted} ${adjusted === 1 ? "band" : "bands"} adjusted` : "No bands adjusted"}${level}`} />
      <SectionLink title={titles.presets} icon={iconPaths.presets} focus={focus === "presets"} onOpen={() => open("presets")}
        description={`${presets.length} presets${games ? ` · ${games} game ${games === 1 ? "sound" : "sounds"}` : ""}`} />
      <SectionLink title={titles.output} icon={iconPaths.output} focus={focus === "output"} onOpen={() => open("output")}
        description={output} />
      <SectionLink title={titles.about} icon={iconPaths.about} focus={focus === "about"} onOpen={() => open("about")}
        description={`Version ${version} · updates`} />
    </PanelSection>
  </>;
}

function EqualizerPage({ page }: { page: Page }) {
  const { snapshot, locked, bandChange, confirm, run, controller, change, five } = page;
  const eq = snapshot.state.working, compensation = snapshot.audio.compensation;
  return <>
    <PanelSection>
      <PanelSectionRow><ActionButton disabled={locked} onClick={page.openFull}>Edit full screen</ActionButton></PanelSectionRow>
    </PanelSection>
    <PanelSection>
      {/* Always ten bands (or five pairs): a placeholder that does nothing shows as a flat band at its usual frequency. */}
      {five ? pairs(eq).map((pair, p) => <GainSlider key={`pair${p}`} label={pair.label}
        value={pair.gain} disabled={locked} onChange={gain => controller.edit(withPairGain(eq, p, gain))} />)
        : eq.bands.map((_, i) => <GainSlider key={i} label={formatHz(bandHz(eq, i))} value={shown(eq, i).gain} disabled={locked}
          onChange={gain => bandChange(i, { gain })} />)}
      <PanelSectionRow><SliderField label="Input level" value={eq.preamp} min={limits.preamp[0]} max={limits.preamp[1]}
        step={0.5} resetValue={0} showValue valueSuffix=" dB" disabled={locked}
        description={compensation < -0.05
          ? `Lowered by ${db(-compensation).slice(1)} to make room for big EQ boosts.`
          : undefined}
        onChange={preamp => change({ preamp })} /></PanelSectionRow>
      <PanelSectionRow><ToggleField label="Five sliders" checked={five} onChange={setFiveBands}
        description="Each slider moves two bands." /></PanelSectionRow>
    </PanelSection>
    <PanelSection>
      <PanelSectionRow><ActionButton disabled={locked} onClick={() => confirm("Reset to flat?",
        `Bands, bass, treble, stereo width and input level return to their defaults. Volume boost stays.${
          snapshot.state.scope ? " Only this game's sound is reset." : ""}`,
        () => run("reset"), "Reset")}>Reset to flat</ActionButton></PanelSectionRow>
    </PanelSection>
  </>;
}

function PresetsPage({ page, pick }: { page: Page; pick(kind: "import" | "export"): void }) {
  const { snapshot, preset, locked, confirm, select, run, named } = page;
  const [files, setFiles] = useState(false);
  return <>
    <PanelSection>
      <PanelSectionRow><DropdownItem key={page.resets.preset} label="Preset" layout="below" childrenContainerWidth="max"
        rgOptions={presetOptions(snapshot.presets)}
        selectedOption={preset.id} disabled={locked} onChange={option => select(option.data)} /></PanelSectionRow>
    </PanelSection>
    <PanelSection title={`${preset.name}${snapshot.dirty ? " · edited" : ""}`}>
      {preset.description && infoRow("About this preset", preset.description)}
      {snapshot.dirty && !preset.factory && <PanelSectionRow><ActionButton disabled={locked}
        description={snapshot.state.scope ? SAVE_REACHES : undefined} onClick={() => run("save")}>Save</ActionButton></PanelSectionRow>}
      {snapshot.dirty && <PanelSectionRow><ActionButton disabled={locked}
        onClick={page.discard}>Discard</ActionButton></PanelSectionRow>}
      <PanelSectionRow><ActionButton disabled={locked}
        onClick={() => named("Save as new preset", "Save", "save_as", preset.name)}>Save as new…</ActionButton></PanelSectionRow>
      {!preset.factory && <>
        <PanelSectionRow><ActionButton disabled={locked}
          onClick={() => named("Rename preset", "Rename", "rename", preset.name)}>Rename…</ActionButton></PanelSectionRow>
        <PanelSectionRow><ActionButton disabled={locked}
          onClick={() => confirm(`Delete “${preset.name}”?`, "The preset is deleted and Flat is selected. Your other presets stay.",
            () => run("delete", { id: preset.id }), "Delete", true)}>Delete</ActionButton></PanelSectionRow>
      </>}
      {preset.factory && snapshot.dirty && infoRow("Built-in preset", "Save as new to keep your changes.")}
    </PanelSection>
    <PanelSection title="Files">
      {detailsRows(files, () => setFiles(!files), [["Export folder", snapshot.export_directory]], <>
        <PanelSectionRow><ActionButton disabled={locked} onClick={() => pick("import")}>Import presets…</ActionButton></PanelSectionRow>
        <PanelSectionRow><ActionButton disabled={locked}
          onClick={() => run("export", { all: false })}>Export this sound</ActionButton></PanelSectionRow>
        <PanelSectionRow><ActionButton disabled={locked}
          onClick={() => run("export", { all: true })}>Export your presets</ActionButton></PanelSectionRow>
        <PanelSectionRow><ActionButton disabled={locked} onClick={() => pick("export")}>Export this sound to…</ActionButton></PanelSectionRow>
      </>, "import or export")}
    </PanelSection>
    {Object.keys(snapshot.state.games).length > 0 && <PanelSection title="Games with their own sound">
      {Object.entries(snapshot.state.games).map(([appid, game]) => <PanelSectionRow key={appid}><ActionButton disabled={locked}
        onClick={() => confirm(`Forget the sound for ${game.name}?`, FORGET,
          () => run("forget_game", { appid }), "Forget", true)}>Forget {game.name}</ActionButton></PanelSectionRow>)}
    </PanelSection>}
  </>;
}

/** The description, plus what tells it apart (the active port, else the unique name) when two outputs share it. */
const outputLabel = (output: Output, all: Output[]) => {
  const twins = all.filter(o => o.description === output.description);
  if (twins.length < 2) return output.description;
  const portTells = !!output.port && new Set(twins.map(o => o.port)).size === twins.length;
  return `${output.description} (${portTells ? output.port : output.name})`;
};

function OutputPage({ page }: { page: Page }) {
  const { run, snapshot: { state, audio }, locked } = page;
  const [details, setDetails] = useState(false);
  const disconnected = state.target && !audio.outputs.some(o => o.name === state.target)
    ? [{ data: state.target, label: "Selected output · disconnected" }] : [];
  const steam = audio.outputs.find(o => o.name === audio.default)?.description || audio.default || "—";
  return <>
    <PanelSection>
      <PanelSectionRow><DropdownItem key={page.resets.output} label="Apply EQ to" layout="below" childrenContainerWidth="max" selectedOption={state.target} disabled={locked}
        strDefaultLabel="Choose an output"
        rgOptions={[...audio.outputs.map(output => ({ data: output.name, label: outputLabel(output, audio.outputs) })), ...disconnected]}
        onChange={option => run("output", { target: option.data, speakers_only: state.speakers_only }, "output")} /></PanelSectionRow>
      <PanelSectionRow><ToggleField key={page.resets.speakers} label="Speakers only" checked={state.speakers_only} disabled={locked}
        description={state.speakers_only ? "No EQ on headphones, HDMI or Bluetooth."
          : "EQ stays on whatever is plugged into the output above. For other headphones or HDMI, choose them there."}
        onChange={speakers_only => run("output", { target: state.target, speakers_only }, "speakers")} /></PanelSectionRow>
      {detailsRows(details, () => setDetails(!details), [
        ["Steam output", steam],
        ...(audio.game_error ? [["Game sound", audio.game_error] as [string, string]] : []),
        ["Volume", "Steam's volume, volume buttons and output choice work as usual."],
      ], <PanelSectionRow><ActionButton disabled={locked || !audio.supported}
        onClick={() => run("refresh")}>Reconnect EQ</ActionButton></PanelSectionRow>)}
    </PanelSection>
  </>;
}

/** The curve at full size in a Steam dialog; `page` is the panel's latest, so its actions see the sound shown now. */
function FullEditor({ controller, page, closeModal }: { controller: Controller; page(): Page; closeModal?(): void }) {
  const view = useSyncExternalStore(controller.subscribe, controller.getSnapshot);
  const five = useFiveBands();
  const [band, setBand] = useState(0);
  const [redraw, setRedraw] = useState(0);  // Like the panel's resets: this dialog is not redrawn with the panel.
  useEffect(() => {  // The QAM's polling pauses while it is hidden: the status line here stays current on its own.
    void controller.refresh();
    const timer = setInterval(() => void controller.refresh(), POLL_MS);
    return () => clearInterval(timer);
  }, []);
  const snapshot = view.snapshot;
  if (!snapshot) return null;
  const { state, presets, dirty, audio } = snapshot;
  const preset = presets.find(p => p.id === state.selected) ?? presets[0];
  const locked = view.busy || !view.connected;
  return <CurveDialog title="Curve editor" closeModal={closeModal}>
    <DialogBody style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column", gap: 8, margin: 0, padding: 0 }}>
      <Focusable flow-children="row" style={{ display: "grid", gridTemplateColumns: "minmax(0, 2fr) minmax(0, 1fr)", gap: 16, alignItems: "end" }}>
        <DropdownItem key={redraw} label="Preset" rgOptions={presetOptions(presets)} selectedOption={state.selected}
          disabled={locked} onChange={option => page().select(option.data, () => setRedraw(n => n + 1))} />
        <ToggleField label="Five sliders" checked={five} onChange={setFiveBands} />
      </Focusable>
      <div style={{ flex: "1 0 260px", minHeight: 260 }}>
        <CurveGraph fullscreen eq={state.working} five={five} disabled={locked} selected={band} select={setBand} edit={controller.edit} />
      </div>
      <div role={view.error ? "alert" : "status"} style={{ fontSize: 14, color: view.error ? colors.error : colors.muted }}>
        {dirty ? "Edited · " : ""}{view.error || (view.saving ? "Applying…" : audio.message)}
        {dirty && state.scope && !preset.factory && <div>{SAVE_REACHES}</div>}</div>
    </DialogBody>
    <DialogFooter style={{ margin: 0, padding: 0, flexShrink: 0 }}>
      <Focusable flow-children="row" style={{ display: "flex", gap: 12, width: "100%" }}>
        <DialogButton style={{ flex: 1 }} disabled={locked || !dirty} onClick={() => page().save()}>{preset.factory ? "Save as new…" : "Save"}</DialogButton>
        <DialogButton style={{ flex: 1 }} disabled={locked || !dirty} onClick={() => page().discard()}>Discard</DialogButton>
        <DialogButton style={{ flex: 1 }} onClick={closeModal}>Done</DialogButton>
      </Focusable>
    </DialogFooter>
  </CurveDialog>;
}

export function App({ controller, files, updates, visible = true, toast }: {
  controller: Controller; files: FileUI; updates?: UpdateController; visible?: boolean;
  /** Shows a short outcome (e.g. where a file was exported); without it the note stays in the panel. */
  toast?(body: string): void;
}) {
  const view = useSyncExternalStore(controller.subscribe, controller.getSnapshot);
  const five = useFiveBands();
  const [section, setSection] = useState<Section | null>(null);
  const [left, setLeft] = useState<Section | null>(null);  // The page just closed, whose row takes focus again.
  const [graphBand, setGraphBand] = useState(0);
  const latest = useRef<Page | null>(null);
  const modals = useRef(new Set<{ Close(): void }>());
  useEffect(() => () => modals.current.forEach(modal => modal.Close()), []);  // An unloaded plugin leaves no dialog open.
  const track = (open: (fnOnClose: () => void) => ShowModalResult) => {
    const modal = open(() => { modals.current.delete(modal); });
    modals.current.add(modal);
  };
  const [picking, setPicking] = useState(false);
  const readAt = useRef(Date.now());  // The backend's last answer, for the note under the values kept after it.
  if (view.connected) readAt.current = Date.now();
  const [resets, setResets] = useState<Record<Toggle, number>>({ enable: 0, own: 0, speakers: 0, preset: 0, output: 0 });
  const reset = (toggle?: Redraw) => {
    if (typeof toggle === "function") toggle();
    else if (toggle) setResets(counts => ({ ...counts, [toggle]: counts[toggle] + 1 }));
  };
  const snapshot = view.snapshot;
  const locked = view.busy || !view.connected || picking;
  useEffect(() => {
    if (!visible) return;
    controller.clearMessage();  // A message from an earlier visit is stale; a current problem shows again.
    void controller.refresh();
    const timer = setInterval(() => void controller.refresh(), POLL_MS);
    return () => clearInterval(timer);
  }, [controller, visible]);
  useEffect(() => {
    controller.onEditRejected = toast;
    return () => { controller.onEditRejected = undefined; };
  }, [controller, toast]);
  useEffect(() => {
    if (!toast || !view.note) return;
    toast(view.note);
    controller.clearMessage();  // The note lives in the controller; a remount must not toast it again.
  }, [toast, view.note]);

  if (!snapshot) return <div className="deq"><style>{styles}</style>
    {statusPlaceholder({ title: "DeckyEQ", label: "DeckyEQ unavailable", error: view.error, onRetry: () => void controller.refresh() })}
    {/* A plugin that cannot start can still be updated. */}
    {view.error && updates && <UpdateSection controller={updates} version={built} />}
  </div>;

  const { state, audio } = snapshot;
  const preset = snapshot.presets.find(p => p.id === state.selected) ?? snapshot.presets[0];
  const navigate = (next: Section | null) => {
    controller.clearMessage();  // Messages belong to the page that caused them.
    setLeft(section);
    setSection(next);
  };
  const confirm = (heading: string, description: string, action: () => void, ok: string, destructive = false, toggle?: Redraw) =>
    void confirmAction(heading, description, ok, action, { destructive, onCancel: () => reset(toggle),
      show: element => track(fnOnClose => showModal(element, undefined, { fnOnClose })) });
  const notify = (text: string) => toast?.(text);
  // Carries the sound this render showed: a dialog confirmed after a game switched it is refused.
  const runIn = (scope: string): Run => (action, payload, toggle) => void controller.action(action, { ...payload, scope }).then(result => {
    if (!result.ok) { notify(result.error || "The operation failed."); reset(toggle); }
  });
  const run = runIn(state.scope);
  // A dialog hides the QAM: a refused name reopens it with what was typed and the reason.
  const named = (title: string, ok: string, action: "save_as" | "rename", initial = "", error?: string) => {
    track(fnOnClose => openWindow(title, close => <NameModal closeModal={close} title={title} ok={ok} initial={initial} error={error} onSubmit={async name => {
      // Like run: the sound this render showed; a game that switched it meanwhile gets the save refused.
      const result = await controller.action(action, action === "rename" ? { name, id: preset.id } : { name, scope: state.scope });
      if (result.ok) return;
      const reason = result.error || "The operation failed.";
      if (nameError(reason)) named(title, ok, action, name, reason);
      else notify(reason);  // e.g. a full library or a switched sound: another name would not fix it.
    }} />, { fnOnClose }));
  };
  const page: Page = {
    controller, snapshot, preset, locked, confirm, run, resets, five, named,
    change: patch => controller.edit({ ...cloneEQ(state.working), ...patch }),
    bandChange: (index, patch) => controller.edit(withBand(state.working, index, patch)),
    select: (id, redraw = () => reset("preset")) => {
      if (id === state.selected) return;
      const apply = () => run("select", { id }, redraw);
      if (snapshot.dirty) confirm("Switch preset?", `Unsaved changes to “${preset.name}” are lost. The saved preset stays.`, apply, "Switch", true, redraw);
      else apply();
    },
    save: () => preset.factory ? named("Save as new preset", "Save", "save_as", preset.name) : run("save"),
    discard: () => confirm("Discard changes?", `Unsaved changes are lost and the saved “${preset.name}” comes back.`,
      () => run("revert", { id: preset.id }), "Discard", true),
    graph: <CurveGraph eq={state.working} five={five} disabled={locked} selected={graphBand} select={setGraphBand} edit={controller.edit} />,
    openFull: () => track(fnOnClose => openWindow("Curve editor",
      close => <FullEditor controller={controller} page={() => latest.current!} closeModal={close} />,
      { strTitle: "Curve editor", bNeverPopOut: true, fnOnClose })),
  };
  latest.current = page;
  const pick = async (kind: "import" | "export") => {
    if (locked) return;
    setPicking(true);
    try {
      controller.clearMessage();
      await controller.flush();
      if (controller.getSnapshot().error) return;  // Keep a failed edit visible instead of exporting around it.
      // The picker can stay open while a game switches the sound: send the scope of the moment it closes.
      const sendNow = () => runIn(controller.getSnapshot().snapshot?.state.scope ?? state.scope);
      if (kind === "import") {
        const path = await files.importFile(snapshot.home);
        if (path) sendNow()("import", { path });
      } else {
        const directory = await files.exportFolder(snapshot.home);
        if (directory) sendNow()("export", { directory, all: false });
      }
    } catch (error) { controller.reportError(error); }
    finally { setPicking(false); }
  };

  const messages = <>
    {view.error && <div className="deq-note deq-error" role="alert">{view.error}</div>}
    {audio.error && audio.error !== view.error && <div className="deq-note deq-error" role="alert">{audio.error}</div>}
    {snapshot.warning && <div className="deq-note deq-error" role="alert">{snapshot.warning}</div>}
    {view.note && !toast && <div className="deq-note" role="status">{view.note}</div>}
  </>;

  if (!section) return <div className="deq"><style>{styles}</style>
    {updates && <UpdateBanner controller={updates} onOpen={() => navigate("about")} />}
    <div className="deq-card">
      <div className="deq-status"><span className={`deq-dot ${audio.phase === "active" && view.connected ? "live" : ""}`} />
        {!view.connected ? "Disconnected" : view.saving || view.busy ? "Applying…" : phases[audio.phase] ?? audio.phase}
      </div>
      <div className="deq-name">{preset.name}{snapshot.dirty ? " · edited" : ""}</div>
      <div className="deq-small">{view.connected ? audio.message : staleNote(Date.now() - readAt.current)}</div>
    </div>
    {messages}
    {(!view.connected || audio.error) && <PanelSection><PanelSectionRow>
      <ActionButton disabled={view.busy} onClick={() => view.connected ? run("refresh") : void controller.refresh()}>
        {view.connected ? "Reconnect EQ" : "Try again"}</ActionButton></PanelSectionRow></PanelSection>}
    <MainPage page={page} open={navigate} focus={visible ? left : null} />
  </div>;

  return <PageShell className="deq" onBack={() => navigate(null)}><style>{styles}</style>
    <PageHeader key={section} title={titles[section]} back="DeckyEQ" onBack={() => navigate(null)} focus={visible} />
    {messages}
    {section !== "about" && audio.phase !== "active" && <div className="deq-note" role="status">{audio.message}</div>}
    {section === "bands" && <EqualizerPage page={page} />}
    {section === "presets" && <PresetsPage page={page} pick={kind => void pick(kind)} />}
    {section === "output" && <OutputPage page={page} />}
    {section === "about" && <AboutPage name="DeckyEQ" version={snapshot.version} license="GPL-3.0-or-later" source="github.com/Rayekkk/DeckyEQ"
      description="A live equalizer with portable presets for your handheld's sound."
      notes="Copyright (c) 2026 Rayek. Dependency notices are included in the plugin package."
      credits={[["PipeWire", "Runs the filters, with DeckyEQ's own limiter. No extra audio packages."]]}
      updates={updates} home={snapshot.home} />}
  </PageShell>;
}
