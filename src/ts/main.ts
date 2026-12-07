import { listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";

import { commands, type Recording } from "./bindings";
import { byId, formatTime } from "./dom";
import { displayTitle, isFavorite, KIND_TITLES, videoFolder, videoName } from "./game";
import { Library, type Shelf } from "./library";
import ListenerManager from "./listeners";
import * as modal from "./modal";
import { Player } from "./player";
import { SettingsView } from "./settings";
import { TrashView } from "./trash";

type View = "library" | "highlights" | "clips" | "discord" | "player" | "trash" | "settings";

const SHELF_OF: Partial<Record<View, Shelf>> = { library: "all", highlights: "highlight", clips: "clip", discord: "discord" };

let returnView: View = "library";

let currentView: View = "library";

const library = new Library({
    open: (videoId) => void openPlayer(videoId),
    remove: (recording) => void removeRecording(recording),
    favorite: toggleFavorite,
    removeMany: (recordings) => removeRecordings(recordings),
    favoriteMany: async (recordings, favorite) => {
        for (const recording of recordings) {
            if (isFavorite(recording.metadata) !== favorite) await commands.toggleFavorite(recording.videoId);
        }
        await library.reload();
    },
});

function removeRecordings(recordings: Recording[]): void {
    modal.confirm(
        `${recordings.length}本の動画をゴミ箱に移動しますか？`,
        "ゴミ箱から元に戻せます。ハイライトやクリップは別の動画なので、選んでいないものは残ります。",
        "ゴミ箱に移動",
        async () => {
            const ids = new Set(recordings.map((recording) => recording.videoId));
            const current = player.current();
            if (current && ids.has(current)) player.release();
            let failed = 0;
            for (const recording of recordings) {
                if (!(await commands.deleteVideo(recording.videoId))) failed += 1;
            }
            library.clearSelection();
            await library.reload();
            if (failed > 0) modal.message("一部を削除できませんでした", `${failed}本は使用中のため移動できませんでした。少し待ってからもう一度試してください。`);
        },
    );
}

const player = new Player({
    back: () => showView(returnView),
    open: (videoId) => void openPlayer(videoId),
    reload: () => library.reload(),
    remove: (recording) => void removeRecording(recording),
    rename: (recording) => renameRecording(recording),
    favorite: toggleFavorite,
});

const settingsView = new SettingsView();

const trashView = new TrashView(async (videoId) => {
    await library.reload();
    if (library.find(videoId)) await openPlayer(videoId);
});

let wasRecording = false;
let recordBusy = false;

function showView(view: View): void {
    if (currentView === "player" && view !== "player") player.release();
    const shelf = SHELF_OF[view];
    if (shelf !== undefined) returnView = view;
    currentView = view;
    byId("view-library").hidden = shelf === undefined;
    byId("view-player").hidden = view !== "player";
    byId("view-settings").hidden = view !== "settings";
    byId("view-trash").hidden = view !== "trash";
    for (const item of document.querySelectorAll<HTMLButtonElement>(".nav-item")) {
        const target = item.dataset.view;
        const active = target === view || (view === "player" && target === returnView);
        item.classList.toggle("active", active);
    }
    if (shelf !== undefined) library.showShelf(shelf);
    if (view === "settings") void settingsView.show();
    if (view === "trash") void trashView.show();
}

async function openPlayer(videoId: string): Promise<void> {
    let recording = library.find(videoId);
    if (!recording) {
        await library.reload();
        recording = library.find(videoId);
    }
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
            showView(returnView);
        }
        const ok = await commands.deleteVideo(recording.videoId);
        if (!ok) modal.message("削除できませんでした", "ファイルが使用中の可能性があります。少し待ってからもう一度試してください。");
        await library.reload();
    };
    if (await commands.confirmDelete()) {
        const title = recording.kind === "game" ? displayTitle(recording) : `${KIND_TITLES[recording.kind]} ${videoName(recording.videoId)}`;
        modal.confirmDelete(title, true, async (dontAskAgain) => {
            if (dontAskAgain) await commands.disableConfirmDelete();
            await remove();
        });
    } else {
        await remove();
    }
}

function renameRecording(recording: Recording): void {
    const folder = videoFolder(recording.videoId);
    const taken = library
        .all()
        .filter((item) => videoFolder(item.videoId) === folder)
        .map((item) => videoName(item.videoId));
    modal.rename(videoName(recording.videoId), taken, async (name) => {
        const newVideoId = `${folder}${name}.mp4`;
        const wasOpen = player.current() === recording.videoId;
        if (wasOpen) player.release();
        const ok = await commands.renameVideo(recording.videoId, `${name}.mp4`);
        await library.reload();
        if (!ok) modal.message("名前を変更できませんでした", "同じ名前のファイルがあるか、ファイルが使用中です。");
        if (wasOpen) await openPlayer(ok ? newVideoId : recording.videoId);
    });
}

async function updateStatus(): Promise<void> {
    try {
        const status = await commands.getRecordingStatus();
        byId("status-dot").classList.toggle("rec", status.recording);
        byId("status-text").textContent = status.recording ? `録画中 ${formatTime(status.elapsed)}` : "待機中";
        byId("status-sub").textContent = status.recording
            ? status.manual
                ? "手動で録画しています"
                : "試合を録画しています"
            : "試合が始まると自動で録画します";
        const button = byId<HTMLButtonElement>("rec-toggle");
        button.textContent = recordBusy ? "…" : status.recording ? "■ 録画終了" : "● 録画開始";
        button.classList.toggle("recording", status.recording);
        button.disabled = recordBusy;
        if (wasRecording && !status.recording) await library.reload();
        wasRecording = status.recording;
    } catch {
        byId("status-text").textContent = "状態を取得できません";
    }
}

async function toggleRecording(): Promise<void> {
    if (recordBusy) return;
    const status = await commands.getRecordingStatus();
    if (status.recording) {
        recordBusy = true;
        void updateStatus();
        try {
            await commands.stopRecording();
        } finally {
            recordBusy = false;
            await updateStatus();
        }
        return;
    }
    const targets = await commands.getCaptureTargets();
    modal.pickTarget(targets, async (target) => {
        recordBusy = true;
        void updateStatus();
        try {
            await commands.startRecording(target);
        } catch (error) {
            modal.message("録画を始められませんでした", String(error));
        } finally {
            recordBusy = false;
            await updateStatus();
        }
    });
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
    byId("rec-toggle").addEventListener("click", () => void toggleRecording());

    const listeners = new ListenerManager();
    listeners.listen_app("RecordingsChanged", async () => {
        await library.reload();
        const current = player.current();
        if (current && !library.find(current)) {
            window.setTimeout(async () => {
                if (player.current() !== current) return;
                await library.reload();
                if (library.find(current)) return;
                player.release();
                showView(returnView);
            }, 3000);
        }
    });
    void listen<{ from: string; to: string }>("video-renamed", async ({ payload }) => {
        await library.reload();
        if (player.current() !== payload.from) return;
        const position = player.position();
        await openPlayer(payload.to);
        player.seekTo(position);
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
    window.setInterval(() => void updateStatus(), 1000);

    await getCurrentWebviewWindow().show();
}

void main();
