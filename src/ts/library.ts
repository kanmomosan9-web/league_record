import { convertFileSrc } from "@tauri-apps/api/core";

import { commands, type Recording, type Thumbnail, type VideoKind } from "./bindings";
import { byId, clockLabel, dateLabel, el, formatTime, icon, ICONS } from "./dom";
import {
    championIcon,
    displayTitle,
    gameMetadata,
    isFavorite,
    KIND_TITLES,
    queueName,
    result,
    RESULT_LABELS,
    videoName,
} from "./game";

type Filter = "all" | "win" | "loss" | "ranked" | "favorite";
export type Shelf = "all" | VideoKind;

const SHELVES: [Shelf, string][] = [
    ["all", "すべて"],
    ["game", "フル録画"],
    ["highlight", "ハイライト"],
    ["clip", "クリップ"],
];

const SHELF_TITLES: Record<Shelf, string> = {
    all: "ライブラリ",
    game: "フル録画",
    highlight: "ハイライト",
    clip: "クリップ",
};

const FILTERS: [Filter, string][] = [
    ["all", "すべて"],
    ["win", "勝利"],
    ["loss", "敗北"],
    ["ranked", "ランク"],
    ["favorite", "お気に入り"],
];

export type LibraryHandlers = {
    open: (videoId: string) => void;
    remove: (recording: Recording) => void;
    favorite: (videoId: string) => Promise<void>;
};

export class Library {
    private recordings: Recording[] = [];
    private filter: Filter = "all";
    private shelf: Shelf = "all";
    private champion: string | null = null;
    private search = "";
    private readonly thumbnails = new Map<string, Thumbnail | null>();
    private readonly pending = new Map<string, HTMLElement[]>();
    private readonly observer = new IntersectionObserver(
        (entries) => {
            for (const entry of entries) {
                if (!entry.isIntersecting) continue;
                const target = entry.target as HTMLElement;
                this.observer.unobserve(target);
                const videoId = target.dataset.videoId;
                if (videoId) void this.loadThumbnail(videoId, target);
            }
        },
        { rootMargin: "300px" },
    );

    constructor(private readonly handlers: LibraryHandlers) {
        byId<HTMLInputElement>("search").addEventListener("input", (event) => {
            this.search = (event.target as HTMLInputElement).value.trim();
            this.render();
        });
    }

    public all(): Recording[] {
        return this.recordings;
    }

    public find(videoId: string): Recording | undefined {
        return this.recordings.find((recording) => recording.videoId === videoId);
    }

    public async reload(): Promise<void> {
        const [recordings, size] = await Promise.all([commands.getRecordingsList(), commands.getRecordingsSize()]);
        this.recordings = recordings.toSorted((a, b) => b.recordedAt - a.recordedAt);
        this.renderStorage(size);
        this.render();
    }

    public showShelf(shelf: Shelf): void {
        this.shelf = shelf;
        byId("library-title").textContent = SHELF_TITLES[shelf];
        this.render();
    }

    private async renderStorage(size: number): Promise<void> {
        const settings = await commands.getSettings();
        const limit = settings.maxRecordingsSizeGb;
        const used = size < 1 ? `${Math.round(size * 1000)} MB` : `${size.toFixed(1)} GB`;
        byId("storage-text").textContent = limit ? `${used} / ${limit} GB` : used;
        const bar = byId("storage-bar");
        bar.parentElement!.hidden = !limit;
        if (limit) bar.style.width = `${Math.min(100, (size / limit) * 100)}%`;
    }

    private matches(recording: Recording): boolean {
        const metadata = gameMetadata(recording.metadata);
        const outcome = result(metadata);
        if (this.shelf !== "all" && recording.kind !== this.shelf) return false;
        switch (this.filter) {
            case "win":
                if (outcome !== "win") return false;
                break;
            case "loss":
                if (outcome !== "loss") return false;
                break;
            case "ranked":
                if (!metadata?.queue.isRanked) return false;
                break;
            case "favorite":
                if (!isFavorite(recording.metadata)) return false;
                break;
            default:
                break;
        }
        const haystack = `${displayTitle(recording)} ${videoName(recording.videoId)}`.toLowerCase();
        if (this.champion !== null && metadata?.championName !== this.champion) return false;
        if (this.search && !haystack.includes(this.search.toLowerCase())) return false;
        return true;
    }

    private render(): void {
        this.renderFilters();
        this.renderChampions();

        const visible = this.recordings.filter((recording) => this.matches(recording));
        byId("library-count").textContent = `${visible.length}本`;
        byId("library-empty").hidden = this.recordings.length > 0;

        const groups = new Map<string, Recording[]>();
        for (const recording of visible) {
            const label = dateLabel(recording.recordedAt);
            const list = groups.get(label) ?? [];
            list.push(recording);
            groups.set(label, list);
        }

        const sections = [...groups].map(([label, items]) =>
            el("section", { class: "group" }, [
                el("h2", { text: label }),
                el(
                    "div",
                    { class: "grid" },
                    items.map((recording) => this.card(recording)),
                ),
            ]),
        );
        if (sections.length === 0 && this.recordings.length > 0) {
            const empty =
                this.shelf === "clip"
                    ? "クリップはまだありません。動画を開いて、切り抜きたい場面の開始と終了を決めると作れます。"
                    : this.shelf === "highlight"
                      ? "ハイライトはまだありません。試合を開いて「ハイライトを作成」を押すと作れます。"
                      : "条件に合う動画がありません";
            sections.push(el("section", { class: "group" }, [el("p", { class: "muted", text: empty })]));
        }
        byId("groups").replaceChildren(...sections);
    }

    private renderFilters(): void {
        const shelves = SHELVES.map(([shelf, label]) => {
            const on = shelf === this.shelf;
            const button = el("button", {
                type: "button",
                class: `chip shelf${on ? " on" : ""}`,
                "aria-pressed": String(on),
                text: label,
            });
            button.addEventListener("click", () => this.showShelf(shelf));
            return button;
        });
        byId("filters").replaceChildren(
            ...shelves,
            el("span", { class: "chip-sep", "aria-hidden": "true" }),
            ...FILTERS.map(([filter, label]) => {
                const button = el("button", {
                    type: "button",
                    class: `chip${filter === this.filter ? " on" : ""}`,
                    "aria-pressed": String(filter === this.filter),
                    text: label,
                });
                button.addEventListener("click", () => {
                    this.filter = filter;
                    this.render();
                });
                return button;
            }),
        );
    }

    private renderChampions(): void {
        const counts = new Map<string, { count: number; recording: Recording }>();
        for (const recording of this.recordings) {
            const metadata = gameMetadata(recording.metadata);
            if (!metadata || recording.kind !== "game") continue;
            const entry = counts.get(metadata.championName);
            counts.set(metadata.championName, { count: (entry?.count ?? 0) + 1, recording });
        }
        const top = [...counts].toSorted((a, b) => b[1].count - a[1].count).slice(0, 6);
        const container = byId("champ-chips");
        if (top.length === 0) {
            container.replaceChildren();
            return;
        }
        container.replaceChildren(
            el("span", { class: "muted small", text: "よく使うチャンピオン" }),
            ...top.map(([name, { count, recording }]) => {
                const on = this.champion === name;
                const button = el(
                    "button",
                    { type: "button", class: `chip champ${on ? " on" : ""}`, "aria-pressed": String(on) },
                    [
                        championIcon(gameMetadata(recording.metadata), name, "size-26"),
                        name,
                        el("span", { class: "count", text: String(count) }),
                    ],
                );
                button.addEventListener("click", () => {
                    this.champion = on ? null : name;
                    this.render();
                });
                return button;
            }),
        );
    }

    private async loadThumbnail(videoId: string, thumb: HTMLElement): Promise<void> {
        if (this.thumbnails.has(videoId)) {
            this.applyThumbnail(thumb, this.thumbnails.get(videoId) ?? null);
            return;
        }
        const waiting = this.pending.get(videoId);
        if (waiting) {
            waiting.push(thumb);
            return;
        }
        this.pending.set(videoId, [thumb]);
        let info: Thumbnail | null = null;
        try {
            info = await commands.getThumbnail(videoId);
        } catch {
            info = null;
        }
        this.thumbnails.set(videoId, info);
        for (const target of this.pending.get(videoId) ?? []) this.applyThumbnail(target, info);
        this.pending.delete(videoId);
    }

    private applyThumbnail(thumb: HTMLElement, info: Thumbnail | null): void {
        if (!info) return;
        const img = el("img", { class: "thumb-img", src: `${convertFileSrc(info.path)}`, alt: "" });
        img.addEventListener("load", () => thumb.classList.add("has-image"), { once: true });
        thumb.prepend(img);
        const duration = thumb.querySelector(".duration");
        if (duration && info.duration > 0) duration.textContent = formatTime(info.duration);
    }

    public forgetThumbnails(): void {
        this.thumbnails.clear();
    }

    private card(recording: Recording): HTMLElement {
        const metadata = gameMetadata(recording.metadata);
        const outcome = result(metadata);
        const favorite = isFavorite(recording.metadata);

        const thumb = el("div", { class: "thumb", "data-video-id": recording.videoId }, [
            el("div", { class: "thumb-fallback" }, [championIcon(metadata, displayTitle(recording), "size-72")]),
            el("div", { class: "thumb-tags" }, [
                el("span", { class: `kind-badge ${recording.kind}`, text: KIND_TITLES[recording.kind] }),
                outcome
                    ? el("span", {
                          class: `pill ${outcome === "win" ? "win" : outcome === "loss" ? "loss" : "none"}`,
                          text: RESULT_LABELS[outcome],
                      })
                    : null,
                recording.kind === "game" && recording.hasHighlight ? el("span", { class: "hl-badge", text: "ハイライトあり" }) : null,
            ]),
            el("div", { class: "thumb-foot" }, [
                metadata
                    ? el("span", { class: "thumb-champ" }, [
                          championIcon(metadata, metadata.championName, "size-26"),
                          `${metadata.stats.kills}/${metadata.stats.deaths}/${metadata.stats.assists}`,
                      ])
                    : el("span"),
                el("span", { class: "duration" }),
            ]),
        ]);
        this.observer.observe(thumb);

        const body = el("div", { class: "card-body" }, [
            el("strong", { class: "card-name", text: videoName(recording.videoId), title: videoName(recording.videoId) }),
            el("span", {
                class: "muted small",
                text: [metadata ? queueName(metadata) : "試合データなし", `${dateLabel(recording.recordedAt)} ${clockLabel(recording.recordedAt)}`].join(" · "),
            }),
        ]);

        const card = el("div", { class: "card-wrap" });
        const open = el("button", { type: "button", class: "card", "aria-label": `${displayTitle(recording)}を再生` }, [
            thumb,
            body,
        ]);
        open.addEventListener("click", () => this.handlers.open(recording.videoId));

        const favButton = el("button", {
            type: "button",
            class: `mini${favorite ? " fav-on" : ""}`,
            "aria-label": favorite ? "お気に入りから外す" : "お気に入りに入れる",
            title: favorite ? "お気に入りから外す" : "お気に入りに入れる",
        });
        favButton.append(icon(ICONS.star, 16, favorite ? "currentColor" : "none"));
        favButton.addEventListener("click", () => void this.handlers.favorite(recording.videoId));

        const deleteButton = el("button", { type: "button", class: "mini", "aria-label": "削除", title: "削除" });
        deleteButton.append(icon(ICONS.trash));
        deleteButton.addEventListener("click", () => this.handlers.remove(recording));

        card.append(open, el("div", { class: "card-actions" }, [favButton, deleteButton]));
        return card;
    }
}
