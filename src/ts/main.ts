import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";

import { commands, type Recording } from "./bindings";
import { byId } from "./dom";
import { displayTitle, videoName } from "./game";
import { Library } from "./library";
import ListenerManager from "./listeners";
import * as modal from "./modal";
import { Player } from "./player";
import { SettingsView } from "./settings";

type View = "library" | "highlights" | "player" | "settings";

let currentView: View = "library";

const library = new Library({
    open: (videoId) => void openPlayer(videoId),
    remove: (recording) => void removeRecording(recording),
    favorite: toggleFavorite,
});

const player = new Player({
    back: () => showView("library"),
    remove: (recording) => void removeRecording(recording),
    rename: (recording) => renameRecording(recording),
    favorite: toggleFavorite,
});

const settingsView = new SettingsView();

function showView(view: View): void {
    if (currentView === "player" && view !== "player") player.release();
    currentView = view;
    byId("view-library").hidden = view !== "library" && view !== "highlights";
    byId("view-player").hidden = view !== "player";
    byId("view-settings").hidden = view !== "settings";
    for (const item of document.querySelectorAll<HTMLButtonElement>(".nav-item")) {
        const target = item.dataset.view;
        const active = target === view || (view === "player" && target === "library");
        item.classList.toggle("active", active);
    }
    if (view === "library" || view === "highlights") library.showHighlights(view === "highlights");
    if (view === "settings") void settingsView.show();
}

async function openPlayer(videoId: string): Promise<void> {
    const recording = library.find(videoId);
    if (!recording) return;
    showView("player");
    await player.open(recording);
}

async function toggleFavorite(videoId: string): Promise<void> {
    await commands.toggleFavorite(videoId);
    await library.reload();
    const recording = library.find(videoId);
    if (recording) await player.refresh(recording);
}

async function removeRecording(recording: Recording): Promise<void> {
    const remove = async () => {
        if (player.current() === recording.videoId) {
            player.release();
            showView("library");
        }
        const ok = await commands.deleteVideo(recording.videoId);
        if (!ok) modal.message("削除できませんでした", "ファイルが使用中の可能性があります。少し待ってからもう一度試してください。");
        await library.reload();
    };
    if (await commands.confirmDelete()) {
        modal.confirmDelete(displayTitle(recording), true, async (dontAskAgain) => {
            if (dontAskAgain) await commands.disableConfirmDelete();
            await remove();
        });
    } else {
        await remove();
    }
}

function renameRecording(recording: Recording): void {
    const taken = library.all().map((item) => videoName(item.videoId));
    modal.rename(videoName(recording.videoId), taken, async (name) => {
        const newVideoId = `${name}.mp4`;
        const wasOpen = player.current() === recording.videoId;
        if (wasOpen) player.release();
        const ok = await commands.renameVideo(recording.videoId, newVideoId);
        await library.reload();
        if (!ok) modal.message("名前を変更できませんでした", "同じ名前のファイルがあるか、ファイルが使用中です。");
        if (wasOpen) await openPlayer(ok ? newVideoId : recording.videoId);
    });
}

async function updateStatus(): Promise<void> {
    try {
        const recording = await commands.isRecording();
        byId("status-dot").classList.toggle("rec", recording);
        byId("status-text").textContent = recording ? "録画中" : "待機中";
        byId("status-sub").textContent = recording ? "試合を録画しています" : "試合が始まると自動で録画します";
    } catch {
        byId("status-text").textContent = "状態を取得できません";
    }
}

function handleKeydown(event: KeyboardEvent): void {
    if (settingsView.isCapturing()) {
        settingsView.captureKey(event);
        return;
    }
    if (modal.isOpen()) {
        if (event.key === "Escape") {
            modal.close();
            event.preventDefault();
        }
        return;
    }
    const target = event.target as HTMLElement;
    if (target.tagName === "INPUT" || target.tagName === "SELECT" || target.tagName === "TEXTAREA") return;
    if (currentView === "player" && player.handleKey(event)) event.preventDefault();
}

async function main(): Promise<void> {
    addEventListener("contextmenu", (event) => event.preventDefault());
    addEventListener("keydown", handleKeydown);

    for (const item of document.querySelectorAll<HTMLButtonElement>(".nav-item")) {
        item.addEventListener("click", () => showView(item.dataset.view as View));
    }
    byId("open-folder").addEventListener("click", () => void commands.openRecordingsFolder());

    const listeners = new ListenerManager();
    listeners.listen_app("RecordingsChanged", async () => {
        await library.reload();
        const current = player.current();
        if (current && !library.find(current)) {
            player.release();
            showView("library");
        }
    });
    listeners.listen_app("MetadataChanged", async ({ payload }) => {
        await library.reload();
        const current = player.current();
        if (current && payload.includes(current)) {
            const recording = library.find(current);
            if (recording) await player.refresh(recording);
        }
    });
    listeners.listen_app("MarkerflagsChanged", async () => player.setFlags(await commands.getMarkerFlags()));

    await library.reload();
    showView("library");
    void updateStatus();
    window.setInterval(() => void updateStatus(), 3000);

    await getCurrentWebviewWindow().show();
}

void main();
