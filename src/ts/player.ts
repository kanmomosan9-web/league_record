import { convertFileSrc } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { join } from "@tauri-apps/api/path";

import { commands, type GameMetadata, type MarkerFlags, type Recording } from "./bindings";
import { byId, clockLabel, dateLabel, el, formatTime, icon, ICONS } from "./dom";
import {
    championIcon,
    detailLabel,
    displayTitle,
    gameMetadata,
    isFavorite,
    isTft,
    KIND_LABELS,
    KIND_TITLES,
    kindEnabled,
    type Kind,
    outcomeLabel,
    queueName,
    result,
    RESULT_LABELS,
    timeline,
    type TimelineEvent,
    sizeLabel,
    toggleKind,
    videoName,
} from "./game";
import * as modal from "./modal";
import { toast } from "./toast";
import { clampRange, groupEvents, pickTickStep, ZOOM_SPANS } from "./timeline";

const EVENT_LEAD = 2;
const SYNC_TOLERANCE = 0.25;
const KINDS: Kind[] = ["kill", "assist", "death", "objective", "structure"];
const MIN_CLIP = 0.5;
const DEFAULT_CLIP = 15;
const MARKER_GAP_PX = 30;

type Track = { name: string; audio: HTMLAudioElement; on: boolean };
type Drag = { mode: "start" | "end" | "move" | "seek"; offset: number };

export type PlayerHandlers = {
    back: () => void;
    open: (videoId: string) => void;
    reload: () => Promise<void>;
    remove: (recording: Recording) => void;
    rename: (recording: Recording) => void;
    favorite: (videoId: string) => Promise<void>;
};

class Scrubber {
    private target: number | null = null;

    constructor(private readonly video: HTMLVideoElement) {
        video.addEventListener("seeked", () => {
            if (this.target === null) return;
            const target = this.target;
            this.target = null;
            if (Math.abs(video.currentTime - target) > 0.05) video.currentTime = target;
        });
    }

    public seek(time: number): void {
        if (this.video.seeking) {
            this.target = time;
            return;
        }
        this.target = null;
        this.video.currentTime = time;
    }
}

export class Player {
    private readonly video = byId<HTMLVideoElement>("video");
    private readonly preview = byId<HTMLVideoElement>("preview");
    private readonly mainScrub = new Scrubber(this.video);
    private readonly previewScrub = new Scrubber(this.preview);
    private recording: Recording | null = null;
    private metadata: GameMetadata | null = null;
    private events: TimelineEvent[] = [];
    private flags: MarkerFlags | null = null;
    private tracks: Track[] = [];
    private videoAudioOn = true;
    private busy = false;
    private loadToken = 0;
    private scrubbing = false;
    private resumeAfterScrub = false;
    private clipOpen = false;
    private clipStart = 0;
    private clipEnd = 0;
    private viewStart = 0;
    private viewSpan = 60;
    private drag: Drag | null = null;
    private clipBusy = false;
    private previewing = false;
    private savedClip: string | null = null;
    private exported: string | null = null;
    private popHideTimer = 0;
    private compressing: { videoId: string; muted: string[] } | null = null;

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
            if (this.previewing && video.currentTime >= this.clipEnd) {
                this.previewing = false;
                video.pause();
            }
        });
        video.addEventListener("loadedmetadata", () => {
            this.renderMarkers();
            this.updateTime();
            if (this.clipOpen) this.renderClip();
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

        this.setupSeekbar();
        this.setupClipEditor();

        byId("p-fav").addEventListener("click", async () => {
            if (!this.recording) return;
            await this.handlers.favorite(this.recording.videoId);
        });
        byId("p-delete").addEventListener("click", () => this.recording && this.handlers.remove(this.recording));
        byId("p-rename").addEventListener("click", () => this.recording && this.handlers.rename(this.recording));
        byId("p-discord").addEventListener("click", () => void this.compressForDiscord());
        byId("p-banner-close").addEventListener("click", () => (byId("p-banner").hidden = true));
        byId("p-banner-folder").addEventListener("click", () => {
            if (this.recording) void this.showInFolder(this.recording.videoId);
        });
        void listen<{ videoId: string; percent: number; attempt: number }>("discord-progress", ({ payload }) => {
            if (this.compressing?.videoId !== payload.videoId) return;
            this.renderCompress(payload.percent, payload.attempt);
        });
        byId("p-folder").addEventListener("click", () => {
            if (this.recording) void this.showInFolder(this.recording.videoId);
        });
        byId("hl-action").addEventListener("click", () => void this.highlightAction());
        byId("hl-folder").addEventListener("click", () => {
            const id = this.recording?.highlightVideoId;
            if (id) void this.showInFolder(id);
        });
        byId("export-audio").addEventListener("click", () => void this.exportAudio());
        byId("export-open").addEventListener("click", () => {
            if (this.exported) this.handlers.open(this.exported);
        });
    }

    public current(): string | null {
        return this.recording?.videoId ?? null;
    }

    public position(): number {
        return this.video.currentTime;
    }

    public seekTo(time: number): void {
        const apply = () => {
            this.video.currentTime = Math.min(time, this.duration() || time);
        };
        if (this.video.readyState >= 1) apply();
        else this.video.addEventListener("loadedmetadata", apply, { once: true });
    }

    public async open(recording: Recording): Promise<void> {
        const token = ++this.loadToken;
        this.release();
        this.recording = recording;
        this.metadata = gameMetadata(recording.metadata);
        this.events = this.metadata ? timeline(this.metadata) : [];
        this.flags = await commands.getMarkerFlags();
        this.renderHeader();
        this.renderKinds();
        this.renderEvents();

        const url = await this.fileUrl(recording.videoId);
        if (token !== this.loadToken) return;
        this.video.src = url;
        this.preview.src = url;
        this.video.muted = false;
        this.video.playbackRate = Number(byId<HTMLSelectElement>("rate").value);
        this.updatePlayButton();

        this.renderHighlightPanel();
        void this.checkBlack(recording.videoId, token);
        await this.loadTracks(token);
    }

    public async refresh(recording: Recording): Promise<void> {
        if (this.recording?.videoId !== recording.videoId) return;
        this.recording = recording;
        this.metadata = gameMetadata(recording.metadata);
        this.events = this.metadata ? timeline(this.metadata) : [];
        this.renderHeader();
        this.renderEvents();
        this.renderHighlightPanel();
        if (this.tracks.length === 0) await this.loadTracks(this.loadToken);
    }

    public setFlags(flags: MarkerFlags): void {
        this.flags = flags;
        this.renderKinds();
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
        for (const media of [this.video, this.preview]) {
            media.removeAttribute("src");
            media.load();
        }
        this.recording = null;
        byId("p-banner").hidden = true;
        this.previewing = false;
        this.savedClip = null;
        this.exported = null;
        this.closeClip();
        this.hidePop();
        byId("clip-note").textContent = "";
        byId("clip-open").hidden = true;
        byId("export-note").textContent = "";
        byId("export-open").hidden = true;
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
            case "c":
            case "C":
                this.toggleClip();
                return true;
            case "i":
            case "I":
                if (!this.clipOpen) return false;
                this.setClip(video.currentTime, Math.max(this.clipEnd, video.currentTime + MIN_CLIP));
                return true;
            case "o":
            case "O":
                if (!this.clipOpen) return false;
                this.setClip(Math.min(this.clipStart, video.currentTime - MIN_CLIP), video.currentTime);
                return true;
            case "Escape":
                if (document.fullscreenElement) return false;
                if (this.clipOpen) {
                    this.closeClip();
                    return true;
                }
                this.handlers.back();
                return true;
            default:
                return false;
        }
    }

    private async fileUrl(videoId: string): Promise<string> {
        const folder = await commands.getRecordingsPath();
        return convertFileSrc(await join(folder, ...videoId.split("/")));
    }

    private async showInFolder(videoId: string): Promise<void> {
        const folder = await commands.getRecordingsPath();
        void commands.showInFolder(await join(folder, ...videoId.split("/")));
    }

    private async checkBlack(videoId: string, token: number): Promise<void> {
        const black = await commands.checkBlackVideo(videoId);
        if (!black || token !== this.loadToken) return;
        this.showError(
            "この録画は映像が真っ黒です。LoL をボーダーレスかウィンドウモードで遊ぶと映るようになります（フルスクリーンでは録画できません）。",
        );
    }

    private duration(): number {
        const duration = this.video.duration;
        return Number.isFinite(duration) && duration > 0 ? duration : 0;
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
        const { currentTime } = this.video;
        const duration = this.duration();
        byId("time").textContent = `${formatTime(currentTime)} / ${formatTime(duration)}`;
        const percent = duration > 0 ? (currentTime / duration) * 100 : 0;
        byId("seek-fill").style.width = `${percent}%`;
        byId("seek-head").style.left = `${percent}%`;
        if (this.clipOpen) this.renderPlayhead();

        let currentIndex = -1;
        for (const [index, event] of this.visibleEvents().entries()) {
            if (event.time - EVENT_LEAD <= currentTime + 0.5) currentIndex = index;
        }
        for (const [index, row] of [...byId("events").children].entries()) {
            row.classList.toggle("current", index === currentIndex);
        }
    }

    private setupSeekbar(): void {
        const seek = byId("seek");
        const timeAt = (clientX: number) => {
            const rect = seek.getBoundingClientRect();
            return Math.min(1, Math.max(0, (clientX - rect.left) / rect.width)) * this.duration();
        };

        seek.addEventListener("pointerdown", (event) => {
            if (this.duration() === 0) return;
            seek.setPointerCapture(event.pointerId);
            this.scrubbing = true;
            this.resumeAfterScrub = !this.video.paused;
            this.previewing = false;
            this.video.pause();
            this.mainScrub.seek(timeAt(event.clientX));
        });
        seek.addEventListener("pointermove", (event) => {
            const time = timeAt(event.clientX);
            if (this.scrubbing) {
                this.mainScrub.seek(time);
                this.showPop(event.clientX, time, []);
                return;
            }
            this.showPop(event.clientX, time, []);
        });
        const finish = () => {
            if (!this.scrubbing) return;
            this.scrubbing = false;
            if (this.resumeAfterScrub) void this.video.play();
        };
        seek.addEventListener("pointerup", finish);
        seek.addEventListener("pointercancel", finish);
        seek.addEventListener("pointerleave", () => {
            if (!this.scrubbing) this.schedulePopHide();
        });
        byId("hover-pop").addEventListener("pointerenter", () => window.clearTimeout(this.popHideTimer));
        byId("hover-pop").addEventListener("pointerleave", () => this.schedulePopHide());
    }

    private showPop(clientX: number, time: number, events: TimelineEvent[]): void {
        if (this.duration() === 0) return;
        window.clearTimeout(this.popHideTimer);
        const pop = byId("hover-pop");
        const wrap = byId("seek-wrap").getBoundingClientRect();
        this.previewScrub.seek(time);
        byId("pop-time").textContent = formatTime(time);

        const list = byId("pop-list");
        list.hidden = events.length === 0;
        list.replaceChildren(
            ...events.map((event) => {
                const row = el("button", { type: "button", class: "pop-row" }, [
                    eventBadge(event.kind, 18),
                    el("span", { class: "pop-label", text: event.label }),
                    el("span", { class: "muted small", text: formatTime(event.time) }),
                ]);
                row.addEventListener("click", () => this.seekEvent(event));
                row.addEventListener("pointerenter", () => this.previewScrub.seek(event.time));
                return row;
            }),
        );

        pop.hidden = false;
        const width = pop.offsetWidth;
        const left = Math.min(Math.max(clientX - wrap.left - width / 2, 0), wrap.width - width);
        pop.style.left = `${left}px`;
    }

    private schedulePopHide(): void {
        window.clearTimeout(this.popHideTimer);
        this.popHideTimer = window.setTimeout(() => this.hidePop(), 180);
    }

    private hidePop(): void {
        window.clearTimeout(this.popHideTimer);
        byId("hover-pop").hidden = true;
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
        byId("kinds-panel").hidden = isTft(metadata);
        const outcome = result(metadata);
        const name = byId("p-name");
        name.replaceChildren(videoName(recording.videoId));
        if (outcome) {
            name.append(
                "　",
                el("span", { class: outcome === "win" ? "win-text" : "loss-text", text: outcomeLabel(metadata) ?? RESULT_LABELS[outcome] }),
            );
        }
        const parts = metadata
            ? [
                  KIND_TITLES[recording.kind],
                  metadata.championName,
                  queueName(metadata),
                  detailLabel(metadata),
              ]
            : [KIND_TITLES[recording.kind], "試合データなし"];
        parts.push(`${dateLabel(recording.recordedAt)} ${clockLabel(recording.recordedAt)}`);
        if (recording.size > 0) parts.push(sizeLabel(recording.size));
        const discord = byId<HTMLButtonElement>("p-discord");
        discord.hidden = recording.kind === "discord";
        discord.disabled = this.compressing !== null;
        discord.textContent = this.compressing ? "圧縮中…" : "Discord用に圧縮";
        byId("compress-overlay").hidden = this.compressing?.videoId !== recording.videoId;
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
                    [eventBadge(kind, 20), KIND_LABELS[kind]],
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
        const duration = this.duration();
        const width = container.clientWidth;
        if (duration === 0 || width === 0) {
            container.replaceChildren();
            return;
        }
        const groups = groupEvents(
            this.visibleEvents().filter((event) => event.time <= duration),
            duration,
            width,
            MARKER_GAP_PX,
        );
        container.replaceChildren(
            ...groups.map((group) => {
                const first = group[0]!;
                const label = group.map((event) => `${formatTime(event.time)} ${event.label}`).join("、");
                const marker = el("button", { type: "button", class: `marker k-${first.kind}`, "aria-label": label }, [
                    eventGlyph(first.kind),
                    group.length > 1 ? el("span", { class: "marker-count", text: String(group.length) }) : null,
                ]);
                marker.style.left = `${(first.time / duration) * 100}%`;
                marker.addEventListener("click", () => this.seekEvent(first));
                marker.addEventListener("pointerenter", () => {
                    const rect = marker.getBoundingClientRect();
                    this.showPop(rect.left + rect.width / 2, first.time, group);
                });
                marker.addEventListener("pointerleave", () => this.schedulePopHide());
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
                    text: this.metadata?.tft
                        ? "TFTの試合には、自動の印は付きません"
                        : this.metadata
                          ? "表示するイベントがありません"
                          : "試合データがないため、イベントは表示できません",
                }),
            );
        } else {
            container.replaceChildren(
                ...events.map((event) => {
                    const row = el("button", { type: "button", class: "event" }, [
                        el("span", { class: "at", text: formatTime(event.time) }),
                        eventBadge(event.kind, 22),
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
        byId("hl-section").hidden =
            !recording || recording.kind === "clip" || (isTft(this.metadata) && (this.metadata?.highlights?.length ?? 0) === 0);
        if (!recording) return;

        if (recording.kind === "discord") {
            folderButton.hidden = true;
            text.textContent = "20MB以下に圧縮した動画です。フォルダで表示して、このファイルを Discord のメッセージ欄にドラッグすると送れます";
            action.hidden = false;
            action.disabled = false;
            action.textContent = "フォルダで表示";
            return;
        }

        if (recording.kind === "highlight") {
            folderButton.hidden = true;
            text.textContent = "キルやアシストの場面をつなげたハイライト動画です";
            action.hidden = recording.sourceVideoId === null;
            action.disabled = false;
            action.textContent = "フル録画を開く";
            return;
        }

        const highlight = recording.highlightVideoId;
        action.hidden = false;
        folderButton.hidden = highlight === null;
        action.disabled = this.busy || (highlight === null && !this.metadata);
        if (this.busy) {
            text.textContent = "ハイライトを作っています…（数秒〜1分ほど）";
            action.textContent = "作成中…";
            return;
        }
        if (highlight) {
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
        if (recording.kind === "discord") {
            void this.showInFolder(recording.videoId);
            return;
        }
        if (recording.kind === "highlight") {
            if (recording.sourceVideoId) this.handlers.open(recording.sourceVideoId);
            return;
        }
        if (recording.highlightVideoId) {
            this.handlers.open(recording.highlightVideoId);
            return;
        }
        this.busy = true;
        this.renderHighlightPanel();
        let message: string | null = null;
        try {
            const path = await commands.createHighlight(recording.videoId);
            if (path === null) message = "ハイライトに入れる場面が見つかりませんでした";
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

    private renderCompress(percent: number, attempt: number): void {
        byId("compress-fill").style.width = `${Math.max(2, percent)}%`;
        byId("compress-text").textContent = `${percent}%`;
        const muted = this.compressing?.muted ?? [];
        const notes = [];
        if (attempt > 1) notes.push(`20MBを少し超えたので、画質を下げて作り直しています（${attempt}回目）`);
        if (muted.length > 0) notes.push(`ミュート中の音声（${muted.join("・")}）は入りません`);
        byId("compress-sub").textContent = notes.join("　");
    }

    private async compressForDiscord(): Promise<void> {
        const recording = this.recording;
        if (!recording || this.compressing) return;
        this.compressing = { videoId: recording.videoId, muted: this.mutedNames() };
        this.video.pause();
        byId("p-banner").hidden = true;
        this.renderHeader();
        this.renderCompress(0, 1);
        const sourceSize = recording.size;
        try {
            const id = await commands.compressForDiscord(recording.videoId, this.mutedTracks());
            this.compressing = null;
            await this.handlers.reload();
            const name = videoName(id);
            const stillHere = this.recording?.videoId === recording.videoId;
            if (stillHere) {
                this.handlers.open(id);
                window.setTimeout(() => this.showDone(id, sourceSize), 400);
            } else if (this.recording) {
                this.renderHeader();
            }
            toast("Discord用の動画ができました", name, "success", stillHere ? [] : [{ label: "開く", run: () => this.handlers.open(id) }]);
        } catch (error) {
            this.compressing = null;
            if (this.recording) this.renderHeader();
            toast("圧縮できませんでした", String(error), "error");
            if (this.recording?.videoId === recording.videoId) modal.message("圧縮できませんでした", String(error));
        }
    }

    private showDone(videoId: string, sourceSize: number): void {
        const recording = this.recording;
        if (recording?.videoId !== videoId) return;
        const sizes = sourceSize > 0 ? `${sizeLabel(recording.size)}（元の動画は ${sizeLabel(sourceSize)}）` : sizeLabel(recording.size);
        byId("p-banner-detail").textContent = `${sizes}　このまま再生して確認できます`;
        const banner = byId("p-banner");
        banner.hidden = false;
        banner.classList.remove("flash");
        void banner.offsetWidth;
        banner.classList.add("flash");
    }

    private mutedTracks(): number[] {
        return this.tracks.flatMap((track, index) => (track.on ? [] : [index + 1]));
    }

    private mutedNames(): string[] {
        return this.tracks.filter((track) => !track.on).map((track) => track.name);
    }

    private async exportAudio(): Promise<void> {
        const recording = this.recording;
        const muted = this.mutedTracks();
        if (!recording || muted.length === 0 || this.clipBusy) return;
        const note = byId("export-note");
        const button = byId<HTMLButtonElement>("export-audio");
        button.disabled = true;
        byId("export-open").hidden = true;
        note.textContent = `${this.mutedNames().join("・")}の音を消した動画を作っています…（1分ほどかかることがあります）`;
        try {
            const id = await commands.exportVideo(recording.videoId, null, null, muted);
            if (this.recording?.videoId !== recording.videoId) return;
            this.exported = id;
            note.textContent = `保存しました（${videoName(id)}）。ライブラリの「クリップ」に並んでいます`;
            byId("export-open").hidden = false;
        } catch (error) {
            note.textContent = String(error);
        } finally {
            button.disabled = false;
        }
        await this.handlers.reload();
    }

    private toggleClip(): void {
        if (this.clipOpen) this.closeClip();
        else this.openClip();
    }

    private openClip(): void {
        const duration = this.duration();
        if (!this.recording || duration === 0) return;
        this.clipOpen = true;
        this.savedClip = null;
        byId("clip-note").textContent = "";
        byId("clip-open").hidden = true;
        const now = this.video.currentTime;
        const [start, end] = clampRange(now, now + DEFAULT_CLIP, duration, MIN_CLIP);
        this.clipStart = start;
        this.clipEnd = end;
        this.viewSpan = ZOOM_SPANS.find((span) => span >= (end - start) * 4) ?? duration;
        this.centerView();
        byId("clip-editor").hidden = false;
        byId("clip-toggle").classList.add("on");
        this.renderClip();
    }

    private closeClip(): void {
        this.clipOpen = false;
        this.previewing = false;
        this.drag = null;
        byId("clip-editor").hidden = true;
        byId("clip-band").hidden = true;
        byId("clip-toggle").classList.remove("on");
    }

    private setClip(start: number, end: number): void {
        const [clampedStart, clampedEnd] = clampRange(start, end, this.duration(), MIN_CLIP);
        this.clipStart = clampedStart;
        this.clipEnd = clampedEnd;
        this.savedClip = null;
        this.renderClip();
    }

    private centerView(): void {
        const duration = this.duration();
        const span = Math.min(this.viewSpan, duration);
        const center = (this.clipStart + this.clipEnd) / 2;
        this.viewSpan = span;
        this.viewStart = Math.min(Math.max(0, center - span / 2), Math.max(0, duration - span));
    }

    private zoom(direction: 1 | -1): void {
        const duration = this.duration();
        const spans = [...ZOOM_SPANS.filter((span) => span < duration), duration];
        const index = spans.findIndex((span) => span >= this.viewSpan - 0.01);
        const next = spans[Math.min(spans.length - 1, Math.max(0, (index === -1 ? spans.length - 1 : index) - direction))];
        if (next === undefined) return;
        this.viewSpan = next;
        this.centerView();
        this.renderClip();
    }

    private setupClipEditor(): void {
        byId("clip-toggle").addEventListener("click", () => this.toggleClip());
        byId("clip-close").addEventListener("click", () => this.closeClip());
        byId("clip-zoom-in").addEventListener("click", () => this.zoom(1));
        byId("clip-zoom-out").addEventListener("click", () => this.zoom(-1));
        byId("clip-preview").addEventListener("click", () => {
            this.video.currentTime = this.clipStart;
            this.previewing = true;
            this.video.play().catch(() => (this.previewing = false));
        });
        byId("clip-save").addEventListener("click", () => void this.saveClip());
        byId("clip-open").addEventListener("click", () => {
            if (this.savedClip) this.handlers.open(this.savedClip);
        });

        const timelineEl = byId("clip-timeline");
        const timeAt = (clientX: number) => {
            const rect = timelineEl.getBoundingClientRect();
            const ratio = (clientX - rect.left) / rect.width;
            return Math.min(this.duration(), Math.max(0, this.viewStart + ratio * this.viewSpan));
        };

        timelineEl.addEventListener("pointerdown", (event) => {
            const target = event.target as HTMLElement;
            const time = timeAt(event.clientX);
            const handle = target.dataset.drag;
            if (handle === "start" || handle === "end") this.drag = { mode: handle, offset: 0 };
            else if (target.id === "clip-box") this.drag = { mode: "move", offset: time - this.clipStart };
            else this.drag = { mode: "seek", offset: 0 };
            timelineEl.setPointerCapture(event.pointerId);
            this.previewing = false;
            this.video.pause();
            this.applyDrag(time);
        });
        timelineEl.addEventListener("pointermove", (event) => {
            if (this.drag) this.applyDrag(timeAt(event.clientX));
        });
        const stop = () => {
            this.drag = null;
        };
        timelineEl.addEventListener("pointerup", stop);
        timelineEl.addEventListener("pointercancel", stop);
        timelineEl.addEventListener(
            "wheel",
            (event) => {
                event.preventDefault();
                this.zoom(event.deltaY < 0 ? 1 : -1);
            },
            { passive: false },
        );
    }

    private applyDrag(time: number): void {
        const drag = this.drag;
        if (!drag) return;
        const duration = this.duration();
        switch (drag.mode) {
            case "start":
                this.clipStart = Math.min(Math.max(0, time), this.clipEnd - MIN_CLIP);
                this.mainScrub.seek(this.clipStart);
                break;
            case "end":
                this.clipEnd = Math.max(Math.min(duration, time), this.clipStart + MIN_CLIP);
                this.mainScrub.seek(this.clipEnd);
                break;
            case "move": {
                const length = this.clipEnd - this.clipStart;
                const start = Math.min(Math.max(0, time - drag.offset), duration - length);
                this.clipStart = start;
                this.clipEnd = start + length;
                this.mainScrub.seek(start);
                break;
            }
            case "seek":
                this.mainScrub.seek(time);
                break;
        }
        this.savedClip = null;
        this.renderClip();
    }

    private renderClip(): void {
        if (!this.clipOpen) return;
        const duration = this.duration();
        const span = this.viewSpan;
        const toPercent = (time: number) => ((time - this.viewStart) / span) * 100;

        const box = byId("clip-box");
        const left = Math.max(0, toPercent(this.clipStart));
        const right = Math.min(100, toPercent(this.clipEnd));
        box.hidden = right <= 0 || left >= 100;
        box.style.left = `${left}%`;
        box.style.width = `${Math.max(0, right - left)}%`;

        const step = pickTickStep(span);
        const ticks: HTMLElement[] = [];
        for (let time = Math.ceil(this.viewStart / step) * step; time <= this.viewStart + span; time += step) {
            const percent = toPercent(time);
            if (percent < 3 || percent > 97) continue;
            const tick = el("span", { class: "tick", text: formatTime(time) });
            tick.style.left = `${percent}%`;
            ticks.push(tick);
        }
        byId("clip-ticks").replaceChildren(...ticks);

        byId("clip-zoom").textContent = span >= duration - 0.01 ? "全体" : `${formatSpan(span)}表示`;
        byId("clip-start").textContent = formatPrecise(this.clipStart);
        byId("clip-end").textContent = formatPrecise(this.clipEnd);
        byId("clip-len").textContent = `${(this.clipEnd - this.clipStart).toFixed(1)}秒`;
        const save = byId<HTMLButtonElement>("clip-save");
        save.disabled = this.clipBusy;
        save.textContent = this.clipBusy ? "保存中…" : "保存";

        const muted = this.mutedNames();
        if (!this.clipBusy && !this.savedClip) {
            byId("clip-note").textContent =
                muted.length > 0
                    ? `ミュート中の音声（${muted.join("・")}）はクリップに入りません`
                    : "つまみを動かして範囲を決めます。I キーで開始、O キーで終了を今の位置にできます";
        }

        const band = byId("clip-band");
        band.hidden = duration === 0;
        if (duration > 0) {
            band.style.left = `${(this.clipStart / duration) * 100}%`;
            band.style.width = `${((this.clipEnd - this.clipStart) / duration) * 100}%`;
        }
        this.renderPlayhead();
    }

    private renderPlayhead(): void {
        const head = byId("clip-playhead");
        const percent = ((this.video.currentTime - this.viewStart) / this.viewSpan) * 100;
        head.hidden = percent < 0 || percent > 100;
        head.style.left = `${percent}%`;
    }

    private async saveClip(): Promise<void> {
        const recording = this.recording;
        if (!recording || this.clipBusy) return;
        this.clipBusy = true;
        this.video.pause();
        const note = byId("clip-note");
        note.textContent = "クリップを作っています…（長さによって数秒〜1分ほど）";
        byId("clip-open").hidden = true;
        this.renderClip();
        try {
            const id = await commands.exportVideo(recording.videoId, this.clipStart, this.clipEnd, this.mutedTracks());
            if (this.recording?.videoId !== recording.videoId) return;
            this.savedClip = id;
            note.textContent = `保存しました（${videoName(id)}）。ライブラリの「クリップ」に並んでいます`;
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
            return (file.NoData.audioTracks ?? []).length > 0;
        })();
        this.renderTracks();
        if (!hasTracks) {
            note.textContent = "この動画は音声が1つにまとまっています";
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
        byId("export-row").hidden = !separate;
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
                    this.renderClip();
                });
                return button;
            }),
        );
        const muted = this.mutedNames();
        byId<HTMLButtonElement>("export-audio").disabled = muted.length === 0;
        if (!this.exported) {
            byId("export-note").textContent =
                muted.length === 0 ? "消したい音声を押してミュートすると、その音声を消した動画を保存できます" : "";
        }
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

function eventGlyph(kind: Kind): SVGSVGElement {
    return icon(ICONS[kind], 14);
}

function eventBadge(kind: Kind, size: number): HTMLElement {
    const badge = el("span", { class: `event-badge k-${kind}` }, [icon(ICONS[kind], Math.round(size * 0.62))]);
    badge.style.width = `${size}px`;
    badge.style.height = `${size}px`;
    return badge;
}

function formatPrecise(seconds: number): string {
    return `${formatTime(seconds)}.${Math.floor((seconds % 1) * 10)}`;
}

function formatSpan(seconds: number): string {
    if (seconds < 60) return `${Math.round(seconds)}秒`;
    const minutes = seconds / 60;
    return Number.isInteger(minutes) ? `${minutes}分` : `${minutes.toFixed(1)}分`;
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
