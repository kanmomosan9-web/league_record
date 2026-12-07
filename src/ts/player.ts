import { convertFileSrc } from "@tauri-apps/api/core";
import { join } from "@tauri-apps/api/path";

import { commands, type GameMetadata, type MarkerFlags, type Recording } from "./bindings";
import { byId, clockLabel, dateLabel, el, formatTime, icon, ICONS } from "./dom";
import {
    championIcon,
    displayTitle,
    gameMetadata,
    isFavorite,
    KIND_LABELS,
    kindEnabled,
    type Kind,
    queueName,
    result,
    RESULT_LABELS,
    timeline,
    type TimelineEvent,
    toggleKind,
} from "./game";

const EVENT_LEAD = 2;
const SYNC_TOLERANCE = 0.25;
const KINDS: Kind[] = ["kill", "assist", "death", "objective", "structure"];

type Source = "full" | "highlight";

type Track = { name: string; audio: HTMLAudioElement; on: boolean };

export type PlayerHandlers = {
    back: () => void;
    remove: (recording: Recording) => void;
    rename: (recording: Recording) => void;
    favorite: (videoId: string) => Promise<void>;
};

export class Player {
    private readonly video = byId<HTMLVideoElement>("video");
    private recording: Recording | null = null;
    private metadata: GameMetadata | null = null;
    private events: TimelineEvent[] = [];
    private flags: MarkerFlags | null = null;
    private tracks: Track[] = [];
    private videoAudioOn = true;
    private source: Source = "full";
    private highlightPath: string | null = null;
    private busy = false;
    private loadToken = 0;

    constructor(private readonly handlers: PlayerHandlers) {
        const video = this.video;
        video.addEventListener("click", () => this.togglePlay());
        video.addEventListener("play", () => {
            this.syncTracks(true);
            this.updatePlayButton();
        });
        video.addEventListener("pause", () => {
            for (const track of this.tracks) track.audio.pause();
            this.updatePlayButton();
        });
        video.addEventListener("seeking", () => this.syncTracks(true));
        video.addEventListener("ratechange", () => {
            for (const track of this.tracks) track.audio.playbackRate = video.playbackRate;
        });
        video.addEventListener("timeupdate", () => {
            this.syncTracks(false);
            this.updateTime();
        });
        video.addEventListener("loadedmetadata", () => {
            this.renderMarkers();
            this.updateTime();
        });
        video.addEventListener("ended", () => this.updatePlayButton());
        video.addEventListener("error", () => this.showError(mediaErrorText(video.error)));

        byId("big-play").addEventListener("click", () => this.togglePlay());
        byId("play").addEventListener("click", () => this.togglePlay());
        byId("prev-ev").addEventListener("click", () => this.jumpEvent(-1));
        byId("next-ev").addEventListener("click", () => this.jumpEvent(1));
        byId("back").addEventListener("click", () => this.handlers.back());
        byId("fullscreen").addEventListener("click", () => this.toggleFullscreen());
        byId<HTMLSelectElement>("rate").addEventListener("change", (event) => {
            video.playbackRate = Number((event.target as HTMLSelectElement).value);
        });
        byId<HTMLInputElement>("volume").addEventListener("input", (event) => {
            const volume = Number((event.target as HTMLInputElement).value);
            video.volume = volume;
            for (const track of this.tracks) track.audio.volume = volume;
        });

        const seek = byId("seek");
        seek.addEventListener("click", (event) => {
            if ((event.target as HTMLElement).classList.contains("marker")) return;
            const rect = seek.getBoundingClientRect();
            const ratio = Math.min(1, Math.max(0, (event.clientX - rect.left) / rect.width));
            if (Number.isFinite(video.duration)) video.currentTime = ratio * video.duration;
        });

        for (const tab of document.querySelectorAll<HTMLButtonElement>("#source-tabs .tab")) {
            tab.addEventListener("click", () => void this.setSource(tab.dataset.source as Source));
        }

        byId("p-fav").addEventListener("click", async () => {
            if (!this.recording) return;
            await this.handlers.favorite(this.recording.videoId);
        });
        byId("p-delete").addEventListener("click", () => this.recording && this.handlers.remove(this.recording));
        byId("p-rename").addEventListener("click", () => this.recording && this.handlers.rename(this.recording));
        byId("p-folder").addEventListener("click", async () => {
            if (!this.recording) return;
            const folder = await commands.getRecordingsPath();
            void commands.showInFolder(await join(folder, this.recording.videoId));
        });
        byId("hl-action").addEventListener("click", () => void this.highlightAction());
        byId("hl-folder").addEventListener("click", () => {
            if (this.highlightPath) void commands.showInFolder(this.highlightPath);
        });
    }

    public current(): string | null {
        return this.recording?.videoId ?? null;
    }

    public async open(recording: Recording): Promise<void> {
        const token = ++this.loadToken;
        this.release();
        this.recording = recording;
        this.metadata = gameMetadata(recording.metadata);
        this.events = this.metadata ? timeline(this.metadata) : [];
        this.flags = await commands.getMarkerFlags();
        this.source = "full";
        this.renderHeader();
        this.renderKinds();
        this.renderEvents();

        const folder = await commands.getRecordingsPath();
        if (token !== this.loadToken) return;
        this.video.src = convertFileSrc(await join(folder, recording.videoId));
        this.video.muted = false;
        this.video.playbackRate = Number(byId<HTMLSelectElement>("rate").value);
        this.updatePlayButton();

        await this.refreshHighlight();
        void this.checkBlack(recording.videoId, token);
        await this.loadTracks(token);
    }

    private async checkBlack(videoId: string, token: number): Promise<void> {
        const black = await commands.checkBlackVideo(videoId);
        if (!black || token !== this.loadToken) return;
        this.showError(
            "この録画は映像が真っ黒です。設定の「画面の取り込み方式」を「ウィンドウ」にして、LoLをボーダーレスかウィンドウモードで遊ぶと映るようになります。",
        );
    }

    public async refresh(recording: Recording): Promise<void> {
        if (this.recording?.videoId !== recording.videoId) return;
        this.recording = recording;
        this.metadata = gameMetadata(recording.metadata);
        this.events = this.metadata ? timeline(this.metadata) : [];
        this.renderHeader();
        this.renderEvents();
        this.renderMarkers();
        await this.refreshHighlight();
        if (this.tracks.length === 0) await this.loadTracks(this.loadToken);
    }

    public setFlags(flags: MarkerFlags): void {
        this.flags = flags;
        this.renderKinds();
        this.renderMarkers();
        this.renderEvents();
    }

    public release(): void {
        this.showError(null);
        this.video.pause();
        for (const track of this.tracks) {
            track.audio.pause();
            track.audio.removeAttribute("src");
            track.audio.load();
        }
        this.tracks = [];
        this.video.removeAttribute("src");
        this.video.load();
        this.recording = null;
        byId("markers").replaceChildren();
    }

    public handleKey(event: KeyboardEvent): boolean {
        const video = this.video;
        switch (event.key) {
            case " ":
                this.togglePlay();
                return true;
            case "ArrowRight":
                if (event.shiftKey) this.jumpEvent(1);
                else video.currentTime = Math.min(video.duration || 0, video.currentTime + 5);
                return true;
            case "ArrowLeft":
                if (event.shiftKey) this.jumpEvent(-1);
                else video.currentTime = Math.max(0, video.currentTime - 5);
                return true;
            case "f":
            case "F":
                this.toggleFullscreen();
                return true;
            case "Escape":
                if (document.fullscreenElement) return false;
                this.handlers.back();
                return true;
            default:
                return false;
        }
    }

    private togglePlay(): void {
        if (this.video.paused) {
            this.video.play().catch((error: unknown) => {
                if (error instanceof DOMException && error.name === "AbortError") return;
                this.showError(`再生できませんでした（${String(error)}）`);
            });
        } else {
            this.video.pause();
        }
    }

    private showError(message: string | null): void {
        const box = byId("video-error");
        box.hidden = message === null;
        box.textContent = message ?? "";
    }

    private toggleFullscreen(): void {
        if (document.fullscreenElement) void document.exitFullscreen();
        else void byId("video-box").requestFullscreen();
    }

    private updatePlayButton(): void {
        const playing = !this.video.paused && !this.video.ended;
        const button = byId("play");
        button.replaceChildren(icon(playing ? ICONS.pause : ICONS.play, 18, "currentColor"));
        button.setAttribute("aria-label", playing ? "一時停止" : "再生");
        byId("big-play").hidden = playing || !this.video.src;
    }

    private updateTime(): void {
        const { currentTime, duration } = this.video;
        byId("time").textContent = `${formatTime(currentTime)} / ${formatTime(duration)}`;
        const percent = Number.isFinite(duration) && duration > 0 ? (currentTime / duration) * 100 : 0;
        byId("seek-fill").style.width = `${percent}%`;
        byId("seek-head").style.left = `${percent}%`;

        let currentIndex = -1;
        if (this.source === "full") {
            for (const [index, event] of this.visibleEvents().entries()) {
                if (event.time - EVENT_LEAD <= currentTime + 0.5) currentIndex = index;
            }
        }
        for (const [index, row] of [...byId("events").children].entries()) {
            row.classList.toggle("current", index === currentIndex);
        }
    }

    private visibleEvents(): TimelineEvent[] {
        const flags = this.flags;
        return flags ? this.events.filter((event) => kindEnabled(event.kind, flags)) : this.events;
    }

    private async seekEvent(event: TimelineEvent): Promise<void> {
        if (this.source !== "full") await this.setSource("full");
        this.video.currentTime = Math.max(0, event.time - EVENT_LEAD);
    }

    private jumpEvent(direction: 1 | -1): void {
        if (this.source !== "full") return;
        const now = this.video.currentTime + EVENT_LEAD;
        const events = this.visibleEvents();
        const target =
            direction > 0
                ? events.find((event) => event.time > now + 0.5)
                : events.toReversed().find((event) => event.time < now - 1.5);
        if (target) void this.seekEvent(target);
    }

    private renderHeader(): void {
        const recording = this.recording;
        if (!recording) return;
        const metadata = this.metadata;
        byId("p-icon").replaceChildren(championIcon(metadata, displayTitle(recording), "size-40"));
        const outcome = result(metadata);
        const name = byId("p-name");
        name.replaceChildren(displayTitle(recording));
        if (outcome) {
            name.append(
                "　",
                el("span", { class: outcome === "win" ? "win-text" : "loss-text", text: RESULT_LABELS[outcome] }),
            );
        }
        const parts = metadata
            ? [queueName(metadata), `${metadata.stats.kills} / ${metadata.stats.deaths} / ${metadata.stats.assists}`]
            : ["試合データなし"];
        parts.push(`${dateLabel(recording.recordedAt)} ${clockLabel(recording.recordedAt)}`);
        byId("p-sub").textContent = parts.join(" · ");
        byId("p-fav").textContent = isFavorite(recording.metadata) ? "★ お気に入り" : "☆ お気に入り";
    }

    private renderKinds(): void {
        const flags = this.flags;
        if (!flags) return;
        const present = new Set(this.events.map((event) => event.kind));
        byId("kinds").replaceChildren(
            ...KINDS.filter((kind) => present.has(kind) || kind !== "structure").map((kind) => {
                const on = kindEnabled(kind, flags);
                const button = el(
                    "button",
                    { type: "button", class: `chip${on ? "" : " off"}`, "aria-pressed": String(on) },
                    [el("span", { class: `kind-dot k-${kind}${kind === "death" ? " square" : ""}` }), KIND_LABELS[kind]],
                );
                button.addEventListener("click", async () => {
                    if (!this.flags) return;
                    const next = toggleKind(kind, this.flags);
                    this.setFlags(next);
                    await commands.setMarkerFlags(next);
                });
                return button;
            }),
        );
    }

    private renderMarkers(): void {
        const container = byId("markers");
        const duration = this.video.duration;
        if (this.source !== "full" || !Number.isFinite(duration) || duration <= 0) {
            container.replaceChildren();
            return;
        }
        container.replaceChildren(
            ...this.visibleEvents()
                .filter((event) => event.time <= duration)
                .map((event) => {
                    const label = `${formatTime(event.time)} ${event.label}`;
                    const marker = el("button", {
                        type: "button",
                        class: `marker k-${event.kind}${event.kind === "death" ? " square" : ""}`,
                        "aria-label": label,
                        title: label,
                    });
                    marker.style.left = `${(event.time / duration) * 100}%`;
                    marker.addEventListener("click", () => void this.seekEvent(event));
                    return marker;
                }),
        );
    }

    private renderEvents(): void {
        const container = byId("events");
        const events = this.visibleEvents();
        if (events.length === 0) {
            container.replaceChildren(
                el("p", {
                    class: "muted small",
                    text: this.metadata ? "表示するイベントがありません" : "試合データがないため、イベントは表示できません",
                }),
            );
        } else {
            container.replaceChildren(
                ...events.map((event) => {
                    const row = el("button", { type: "button", class: "event" }, [
                        el("span", { class: "at", text: formatTime(event.time) }),
                        el("span", { class: `kind-dot k-${event.kind}${event.kind === "death" ? " square" : ""}` }),
                        el("span", { text: event.label }),
                    ]);
                    row.addEventListener("click", () => void this.seekEvent(event));
                    return row;
                }),
            );
        }
        this.renderMarkers();
        this.updateTime();
    }

    private async refreshHighlight(): Promise<void> {
        const recording = this.recording;
        if (!recording) return;
        this.highlightPath = await commands.getHighlight(recording.videoId);
        byId("source-tabs").hidden = this.highlightPath === null;
        this.renderTabs();
        this.renderHighlightPanel();
    }

    private renderTabs(): void {
        for (const tab of document.querySelectorAll<HTMLButtonElement>("#source-tabs .tab")) {
            tab.classList.toggle("on", tab.dataset.source === this.source);
        }
    }

    private renderHighlightPanel(): void {
        const text = byId("hl-text");
        const action = byId<HTMLButtonElement>("hl-action");
        byId("hl-folder").hidden = this.highlightPath === null;
        action.disabled = this.busy || (this.highlightPath === null && !this.metadata);
        if (this.busy) {
            text.textContent = "ハイライトを作っています…（数秒〜1分ほど）";
            action.textContent = "作成中…";
            return;
        }
        if (!this.metadata) {
            text.textContent = "試合データがないため、ハイライトは作れません";
            action.textContent = "ハイライトを作成";
            return;
        }
        const count = this.events.filter((event) => event.kind === "kill" || event.kind === "assist").length;
        if (this.highlightPath) {
            text.textContent = "キルやアシストの場面をつなげたハイライトがあります";
            action.textContent = this.source === "highlight" ? "試合全体に戻る" : "ハイライトを再生";
        } else {
            text.textContent = `キル・アシスト${count}件の前後を切り出してつなげます（設定で変更できます）`;
            action.textContent = "ハイライトを作成";
        }
    }

    private async highlightAction(): Promise<void> {
        const recording = this.recording;
        if (!recording || this.busy) return;
        if (this.highlightPath) {
            await this.setSource(this.source === "highlight" ? "full" : "highlight");
            return;
        }
        this.busy = true;
        this.renderHighlightPanel();
        try {
            const path = await commands.createHighlight(recording.videoId);
            if (path === null) byId("hl-text").textContent = "ハイライトに入れる場面が見つかりませんでした";
        } catch (error) {
            byId("hl-text").textContent = String(error);
        } finally {
            this.busy = false;
        }
        if (this.recording?.videoId !== recording.videoId) return;
        const shownMessage = byId("hl-text").textContent;
        await this.refreshHighlight();
        if (!this.highlightPath && shownMessage) byId("hl-text").textContent = shownMessage;
    }

    private async setSource(source: Source): Promise<void> {
        const recording = this.recording;
        if (!recording || source === this.source) return;
        if (source === "highlight" && !this.highlightPath) return;
        this.video.pause();
        this.source = source;
        if (source === "highlight") {
            this.video.src = convertFileSrc(this.highlightPath!);
        } else {
            const folder = await commands.getRecordingsPath();
            this.video.src = convertFileSrc(await join(folder, recording.videoId));
        }
        this.applyAudio();
        this.renderTabs();
        this.renderHighlightPanel();
        this.renderTracks();
        this.renderMarkers();
        this.updatePlayButton();
    }

    private async loadTracks(token: number): Promise<void> {
        const recording = this.recording;
        if (!recording) return;
        const note = byId("tracks-note");
        const hasTracks = (() => {
            const file = recording.metadata;
            if (!file) return false;
            if ("Metadata" in file) return (file.Metadata.audioTracks ?? []).length > 0;
            if ("Deferred" in file) return (file.Deferred.audioTracks ?? []).length > 0;
            return false;
        })();
        this.renderTracks();
        if (!hasTracks) {
            note.textContent = "この録画は音声が1つにまとまっています";
            return;
        }
        note.textContent = "音声トラックを準備しています…";
        const files = await commands.getAudioTracks(recording.videoId);
        if (token !== this.loadToken) return;
        if (files.length === 0) {
            note.textContent = "音声トラックを分けられなかったため、まとめた音声で再生します";
            return;
        }
        this.tracks = files.map((file) => {
            const audio = new Audio(convertFileSrc(file.path));
            audio.preload = "auto";
            audio.volume = this.video.volume;
            audio.playbackRate = this.video.playbackRate;
            return { name: file.name, audio, on: true };
        });
        note.textContent = "";
        this.applyAudio();
        this.renderTracks();
        if (!this.video.paused) this.syncTracks(true);
    }

    private applyAudio(): void {
        const separate = this.source === "full" && this.tracks.length > 0;
        this.video.muted = separate ? true : !this.videoAudioOn;
        for (const track of this.tracks) {
            track.audio.muted = !separate || !track.on;
            if (!separate) track.audio.pause();
        }
        if (separate && !this.video.paused) this.syncTracks(true);
    }

    private syncTracks(force: boolean): void {
        if (this.source !== "full") return;
        const video = this.video;
        for (const track of this.tracks) {
            const audio = track.audio;
            if (force || Math.abs(audio.currentTime - video.currentTime) > SYNC_TOLERANCE) {
                audio.currentTime = video.currentTime;
            }
            if (video.paused || video.seeking) {
                if (!audio.paused) audio.pause();
            } else if (audio.paused) {
                void audio.play();
            }
        }
    }

    private renderTracks(): void {
        const container = byId("tracks");
        const separate = this.source === "full" && this.tracks.length > 0;
        if (!separate) {
            const on = this.videoAudioOn;
            const button = this.trackButton(this.source === "highlight" ? "音声（まとめ）" : "音声", on);
            button.addEventListener("click", () => {
                this.videoAudioOn = !this.videoAudioOn;
                this.applyAudio();
                this.renderTracks();
            });
            container.replaceChildren(button);
            return;
        }
        container.replaceChildren(
            ...this.tracks.map((track) => {
                const button = this.trackButton(track.name, track.on);
                button.addEventListener("click", () => {
                    track.on = !track.on;
                    this.applyAudio();
                    this.renderTracks();
                });
                return button;
            }),
        );
    }

    private trackButton(name: string, on: boolean): HTMLButtonElement {
        const button = el("button", {
            type: "button",
            class: `chip${on ? " on" : " off"}`,
            "aria-pressed": String(on),
        });
        button.append(icon(on ? ICONS.speaker : ICONS.muted), name);
        return button;
    }
}

function mediaErrorText(error: MediaError | null): string {
    switch (error?.code) {
        case MediaError.MEDIA_ERR_NETWORK:
            return "動画ファイルを読み込めませんでした";
        case MediaError.MEDIA_ERR_DECODE:
            return "動画ファイルが壊れているか、途中までしか保存されていません";
        case MediaError.MEDIA_ERR_SRC_NOT_SUPPORTED:
            return "この動画ファイルは開けませんでした（ファイルが見つからないか、形式に対応していません）";
        default:
            return "動画を再生できませんでした";
    }
}
