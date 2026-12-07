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
    KIND_TITLES,
    kindEnabled,
    type Kind,
    queueName,
    result,
    RESULT_LABELS,
    timeline,
    type TimelineEvent,
    toggleKind,
    videoName,
} from "./game";

const EVENT_LEAD = 2;
const SYNC_TOLERANCE = 0.25;
const KINDS: Kind[] = ["kill", "assist", "death", "objective", "structure"];
const MIN_CLIP = 0.5;
const DEFAULT_CLIP = 15;

type Track = { name: string; audio: HTMLAudioElement; on: boolean };

export type PlayerHandlers = {
    back: () => void;
    open: (videoId: string) => void;
    reload: () => Promise<void>;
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
    private highlightId: string | null = null;
    private busy = false;
    private loadToken = 0;
    private clipStart: number | null = null;
    private clipEnd: number | null = null;
    private clipBusy = false;
    private previewing = false;
    private savedClip: string | null = null;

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
            if (this.previewing && this.clipEnd !== null && video.currentTime >= this.clipEnd) {
                this.previewing = false;
                video.pause();
            }
        });
        video.addEventListener("loadedmetadata", () => {
            this.renderMarkers();
            this.renderClip();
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
        byId("hl-folder").addEventListener("click", async () => {
            if (!this.highlightId) return;
            const folder = await commands.getRecordingsPath();
            void commands.showInFolder(await join(folder, ...this.highlightId.split("/")));
        });

        byId("clip-in").addEventListener("click", () => this.setClipStart());
        byId("clip-out").addEventListener("click", () => this.setClipEnd());
        byId("clip-preview").addEventListener("click", () => this.previewClip());
        byId("clip-clear").addEventListener("click", () => this.clearClip());
        byId("clip-save").addEventListener("click", () => void this.saveClip());
        byId("clip-open").addEventListener("click", () => {
            if (this.savedClip) this.handlers.open(this.savedClip);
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
        this.highlightId = recording.kind === "game" && recording.hasHighlight ? highlightIdOf(recording.videoId) : null;
        this.renderHeader();
        this.renderKinds();
        this.renderEvents();

        const folder = await commands.getRecordingsPath();
        if (token !== this.loadToken) return;
        this.video.src = convertFileSrc(await join(folder, ...recording.videoId.split("/")));
        this.video.muted = false;
        this.video.playbackRate = Number(byId<HTMLSelectElement>("rate").value);
        this.updatePlayButton();

        this.renderHighlightPanel();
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
        if (recording.kind === "game" && recording.hasHighlight) this.highlightId = highlightIdOf(recording.videoId);
        this.renderHeader();
        this.renderEvents();
        this.renderMarkers();
        this.renderHighlightPanel();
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
        this.highlightId = null;
        this.clipStart = null;
        this.clipEnd = null;
        this.previewing = false;
        this.savedClip = null;
        byId("clip-note").textContent = "";
        byId("clip-open").hidden = true;
        this.renderClip();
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
            case "i":
            case "I":
                this.setClipStart();
                return true;
            case "o":
            case "O":
                this.setClipEnd();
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
        this.previewing = false;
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
        for (const [index, event] of this.visibleEvents().entries()) {
            if (event.time - EVENT_LEAD <= currentTime + 0.5) currentIndex = index;
        }
        for (const [index, row] of [...byId("events").children].entries()) {
            row.classList.toggle("current", index === currentIndex);
        }
    }

    private visibleEvents(): TimelineEvent[] {
        const flags = this.flags;
        return flags ? this.events.filter((event) => kindEnabled(event.kind, flags)) : this.events;
    }

    private seekEvent(event: TimelineEvent): void {
        this.video.currentTime = Math.max(0, event.time - EVENT_LEAD);
    }

    private jumpEvent(direction: 1 | -1): void {
        const now = this.video.currentTime + EVENT_LEAD;
        const events = this.visibleEvents();
        const target =
            direction > 0
                ? events.find((event) => event.time > now + 0.5)
                : events.toReversed().find((event) => event.time < now - 1.5);
        if (target) this.seekEvent(target);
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
        if (recording.kind !== "game") parts.unshift(KIND_TITLES[recording.kind]);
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
        if (!Number.isFinite(duration) || duration <= 0) {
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
                    marker.addEventListener("click", () => this.seekEvent(event));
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
                    row.addEventListener("click", () => this.seekEvent(event));
                    return row;
                }),
            );
        }
        this.renderMarkers();
        this.updateTime();
    }

    private renderHighlightPanel(): void {
        const recording = this.recording;
        const text = byId("hl-text");
        const action = byId<HTMLButtonElement>("hl-action");
        const folderButton = byId("hl-folder");
        byId("hl-section").hidden = !recording || recording.kind === "clip";
        if (!recording) return;

        if (recording.kind === "highlight") {
            folderButton.hidden = true;
            text.textContent = "キルやアシストの場面をつなげたハイライト動画です";
            action.hidden = recording.sourceVideoId === null;
            action.disabled = false;
            action.textContent = "試合全体を開く";
            return;
        }

        action.hidden = false;
        folderButton.hidden = this.highlightId === null;
        action.disabled = this.busy || (this.highlightId === null && !this.metadata);
        if (this.busy) {
            text.textContent = "ハイライトを作っています…（数秒〜1分ほど）";
            action.textContent = "作成中…";
            return;
        }
        if (this.highlightId) {
            text.textContent = "この試合のハイライト動画があります（ライブラリの「ハイライト」にも並んでいます）";
            action.textContent = "ハイライトを開く";
            return;
        }
        if (!this.metadata) {
            text.textContent = "試合データがないため、ハイライトは作れません";
            action.textContent = "ハイライトを作成";
            return;
        }
        const count = this.events.filter((event) => event.kind === "kill" || event.kind === "assist").length;
        text.textContent = `キル・アシスト${count}件の前後を切り出して、別の動画として保存します（設定で変更できます）`;
        action.textContent = "ハイライトを作成";
    }

    private async highlightAction(): Promise<void> {
        const recording = this.recording;
        if (!recording || this.busy) return;
        if (recording.kind === "highlight") {
            if (recording.sourceVideoId) this.handlers.open(recording.sourceVideoId);
            return;
        }
        if (this.highlightId) {
            this.handlers.open(this.highlightId);
            return;
        }
        this.busy = true;
        this.renderHighlightPanel();
        let message: string | null = null;
        try {
            const path = await commands.createHighlight(recording.videoId);
            if (path === null) message = "ハイライトに入れる場面が見つかりませんでした";
            else if (this.recording?.videoId === recording.videoId) this.highlightId = highlightIdOf(recording.videoId);
        } catch (error) {
            message = String(error);
        } finally {
            this.busy = false;
        }
        await this.handlers.reload();
        if (this.recording?.videoId !== recording.videoId) return;
        this.renderHighlightPanel();
        if (message) byId("hl-text").textContent = message;
    }

    private setClipStart(): void {
        if (!this.recording) return;
        const now = this.video.currentTime;
        this.clipStart = now;
        if (this.clipEnd !== null && this.clipEnd - now < MIN_CLIP) this.clipEnd = null;
        this.savedClip = null;
        this.renderClip();
    }

    private setClipEnd(): void {
        if (!this.recording) return;
        const now = this.video.currentTime;
        this.clipEnd = now;
        if (this.clipStart === null || now - this.clipStart < MIN_CLIP) this.clipStart = Math.max(0, now - DEFAULT_CLIP);
        this.savedClip = null;
        this.renderClip();
    }

    private clearClip(): void {
        this.clipStart = null;
        this.clipEnd = null;
        this.previewing = false;
        this.renderClip();
    }

    private previewClip(): void {
        if (this.clipStart === null || this.clipEnd === null) return;
        this.video.currentTime = this.clipStart;
        this.previewing = true;
        this.video.play().catch(() => (this.previewing = false));
    }

    private renderClip(): void {
        const start = this.clipStart;
        const end = this.clipEnd;
        const ready = start !== null && end !== null && end - start >= MIN_CLIP;
        const range = byId("clip-range");
        if (start === null && end === null) range.textContent = "開始と終了を決めてください";
        else if (!ready) range.textContent = `${formatTime(start ?? 0)} 〜 （終了を決めてください）`;
        else range.textContent = `${formatTime(start!)} 〜 ${formatTime(end!)}（${Math.round(end! - start!)}秒）`;

        byId<HTMLButtonElement>("clip-save").disabled = !ready || this.clipBusy;
        byId<HTMLButtonElement>("clip-save").textContent = this.clipBusy ? "保存中…" : "クリップを保存";
        byId("clip-preview").hidden = !ready;
        byId("clip-clear").hidden = start === null && end === null;

        const band = byId("clip-band");
        const duration = this.video.duration;
        if (start === null || !Number.isFinite(duration) || duration <= 0) {
            band.hidden = true;
            return;
        }
        const left = (start / duration) * 100;
        const right = ((end ?? start) / duration) * 100;
        band.hidden = false;
        band.style.left = `${left}%`;
        band.style.width = `${Math.max(0.4, right - left)}%`;
    }

    private async saveClip(): Promise<void> {
        const recording = this.recording;
        const start = this.clipStart;
        const end = this.clipEnd;
        if (!recording || start === null || end === null || this.clipBusy) return;
        this.clipBusy = true;
        this.video.pause();
        const note = byId("clip-note");
        note.textContent = "クリップを作っています…（長さによって数秒〜1分ほど）";
        byId("clip-open").hidden = true;
        this.renderClip();
        try {
            const id = await commands.createClip(recording.videoId, start, end);
            if (this.recording?.videoId !== recording.videoId) return;
            this.savedClip = id;
            this.clipStart = null;
            this.clipEnd = null;
            note.textContent = `保存しました（${videoName(id)}）。ライブラリの「クリップ」にも並んでいます`;
            byId("clip-open").hidden = false;
        } catch (error) {
            note.textContent = String(error);
        } finally {
            this.clipBusy = false;
            this.renderClip();
        }
        await this.handlers.reload();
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
        const separate = this.tracks.length > 0;
        this.video.muted = separate ? true : !this.videoAudioOn;
        for (const track of this.tracks) {
            track.audio.muted = !separate || !track.on;
            if (!separate) track.audio.pause();
        }
        if (separate && !this.video.paused) this.syncTracks(true);
    }

    private syncTracks(force: boolean): void {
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
        const separate = this.tracks.length > 0;
        if (!separate) {
            const on = this.videoAudioOn;
            const button = this.trackButton("音声", on);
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

function highlightIdOf(videoId: string): string {
    return `highlights/${videoName(videoId)}.mp4`;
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
