import { Canvas, cleanup, effect, openUrl, platform, signal, Text, token, View } from "nsh";
import { Button, Tooltip } from "nsh/base";
import { checkForUpdate, downloadUpdate, installAndRestart, shellInfo, type AppUpdate } from "nsh/updater";
import { WorkspaceIcon } from "kithscope/workspace";
import { Control, font, IconButton, Motion } from "./Controls";

const releasePage = "https://github.com/zchen654/kithscope/releases/latest";
type State =
  | { phase: "available" | "ready" | "restarting"; offer: AppUpdate }
  | { phase: "downloading"; offer: AppUpdate; percent: number | null };

export function useAppUpdate(workspaceReady: () => boolean) {
  const state = signal<State | null>(null);
  const notice = signal("");
  let checked = false;
  let generation = 0;
  cleanup(() => { generation++; });

  const supported = platform.os === "macos" && shellInfo().version != null;
  const checking = signal(false);
  const checkStatus = signal("");

  async function check(manual: boolean) {
    if (!supported || checking() || state()) return;
    const request = ++generation;
    checking.set(true);
    checkStatus.set("");
    try {
      const offer = await checkForUpdate();
      if (request !== generation) return;
      if (offer) state.set({phase:"available", offer});
      else if (manual) checkStatus.set("Kithscope is up to date.");
    } catch {
      if (manual && request === generation) checkStatus.set("Couldn’t check for updates. Try again.");
    } finally {
      if (request === generation) checking.set(false);
    }
  }

  effect(() => {
    if (!supported || checked || !workspaceReady()) return;
    checked = true;
    void check(false);
  });

  async function activate() {
    const current = state();
    if (!current || current.phase === "downloading" || current.phase === "restarting") return;
    const {offer, phase} = current;
    if (!offer.canInstall) {
      notice.set("Kithscope can’t update from this location.");
      return;
    }

    const request = ++generation;
    notice.set("");
    if (phase === "ready") {
      state.set({phase:"restarting", offer});
      try {
        await installAndRestart();
      } catch {
        if (request !== generation) return;
        state.set({phase:"ready", offer});
        notice.set("Couldn’t install the update. Try restarting to update again.");
      }
      return;
    }

    state.set({phase:"downloading", offer, percent:null});
    try {
      await downloadUpdate(({received, total}) => {
        if (request !== generation) return;
        const active = state();
        const percent = total && total > 0 ? Math.min(100, Math.floor(100 * received / total)) : null;
        if (active?.phase === "downloading" && active.percent !== percent) {
          state.set({phase:"downloading", offer, percent});
        }
      });
      if (request === generation) state.set({phase:"ready", offer});
    } catch (error) {
      if (request !== generation) return;
      state.set({phase:"available", offer});
      notice.set(/SHA-256|the manifest says|download refused/i.test(String(error))
        ? "The update failed verification. Try downloading again."
        : "The update download failed. Try downloading again.");
    }
  }

  return {supported, state, notice, activate, checking, checkStatus, check};
}

function downloadProgress(percent: number | null) {
  return percent === null ? "Downloading…" : `Downloading · ${percent}%`;
}

export function updateActionLabel(state: State) {
  switch (state.phase) {
    case "available": return `Download Kithscope ${state.offer.version}`;
    case "downloading": return `${downloadProgress(state.percent)} · Kithscope ${state.offer.version}`;
    case "ready": return "Restart Kithscope to update";
    case "restarting": return "Restarting Kithscope";
  }
}

export function AppUpdateButton(props: {state: State; onPress: () => void}) {
  const still = Motion();
  const downloading = () => props.state.phase === "downloading";
  const available = () => props.state.phase === "available";
  const percent = () => props.state.phase === "downloading" ? props.state.percent : null;
  const progress = () => downloadProgress(percent());
  // Keep the tooltip node while the percent text changes, so a visible hint stays open.
  const hint = <Tooltip offset={6} class="rounded-(--radius) bg-foreground px-2.5 py-1.5 shadow-md">
    <Text class={`${font.label} text-background`}>{available() ? `Version ${props.state.offer.version} is available` : downloading() ? progress() : "Restart to update"}</Text>
  </Tooltip>;
  return <Button testID="app-update" accessibilityLabel={updateActionLabel(props.state)} busy={downloading() || props.state.phase === "restarting"}
    tooltip={hint}
    onPress={props.onPress}
    class="size-7 shrink-0 items-center justify-center rounded-full focus-visible:outline-2 focus-visible:outline-ring focus-visible:outline-offset-2"
    classList={{
      "bg-primary/12 hover:bg-primary/18 active:bg-primary/24":available(),
      "bg-primary hover:opacity-90 active:opacity-80":!available()&&!downloading(),
    }}>
    <If when={available()}><WorkspaceIcon name="download" accent class="size-4"/></If>
    <If when={!available()&&!downloading()}><WorkspaceIcon name="rotate-ccw" inverse class="size-4"/></If>
    <If when={downloading()}>
      <Canvas accessibilityElementsHidden class="pointer-events-none size-6"
        classList={{"animate-spin":percent()===null&&!still()}} draw={(cx,{width,height})=>{
          const x = width / 2, y = height / 2, radius = Math.min(x,y) * 0.75;
          cx.lineWidth = 2.6;
          cx.lineCap = "round";
          cx.strokeStyle = token("line");
          cx.beginPath();
          cx.arc(x,y,radius,0,2*Math.PI);
          cx.stroke();
          const portion = (percent() ?? 25) / 100;
          if (portion > 0) {
            const top = -Math.PI / 2;
            cx.strokeStyle = token("primary");
            cx.beginPath();
            cx.arc(x,y,radius,top,top+2*Math.PI*portion);
            cx.stroke();
          }
        }}/>
    </If>
  </Button>;
}

export function AppUpdateNotice(props: {reason: string; onDismiss: () => void}) {
  return <View class="absolute bottom-3 inset-x-0 items-center pointer-events-none">
    <View role="alert" class="max-w-[560px] pointer-events-auto rounded-xl bg-popover border border-line shadow-lg pl-3 pr-1 py-1 flex-row items-center gap-2">
      <WorkspaceIcon name="triangle-alert" class="size-[14px] shrink-0"/>
      <Text class={`${font.caption} text-foreground flex-1 min-w-0`}>{props.reason}</Text>
      <Control outlined compact label="Open Releases" onPress={()=>{ void openUrl(releasePage); }}/>
      <IconButton label="Dismiss update notice" icon="x" onPress={props.onDismiss}/>
    </View>
  </View>;
}
