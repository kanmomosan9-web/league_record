import { convertFileSrc } from "@tauri-apps/api/core";

import { commands, type TrashItem } from "./bindings";
import { byId, el } from "./dom";
import { championIcon, gameMetadata, KIND_TITLES, videoName } from "./game";
import * as modal from "./modal";

const DAY = 86_400_000;

function kindOf(videoId: string): "game" | "highlight" | "clip" | "discord" {
    if (videoId.startsWith("highlights/")) return "highlight";
    if (videoId.startsWith("discord/")) return "discord";
    if (videoId.startsWith("clips/")) return "clip";
    return "game";
}

export function daysLeft(expiresAt: number, now: number): number {
    return Math.max(0, Math.ceil((expiresAt - now) / DAY));
}

export class TrashView {
    constructor(private readonly onRestored: (videoId: string) => Promise<void>) {
        byId("trash-empty-all").addEventListener("click", () => {
            modal.confirm("ゴミ箱を空にしますか？", "ゴミ箱の動画をすべて完全に削除します。元には戻せません。", "完全に削除", async () => {
                await commands.emptyTrash();
                await this.show();
            });
        });
    }

    public async show(): Promise<void> {
        const [items, settings] = await Promise.all([commands.getTrash(), commands.getSettings()]);
        byId("trash-note").textContent = `削除した動画は${settings.trashDays}日たつと完全に削除されます`;
        byId("trash-count").textContent = `${items.length}本`;
        byId<HTMLButtonElement>("trash-empty-all").disabled = items.length === 0;
        const grid = byId("trash-grid");
        if (items.length === 0) {
            grid.replaceChildren(el("p", { class: "muted", text: "ゴミ箱は空です" }));
            return;
        }
        grid.replaceChildren(...items.map((item) => this.card(item)));
    }

    private card(item: TrashItem): HTMLElement {
        const metadata = gameMetadata(item.metadata);
        const kind = kindOf(item.videoId);
        const left = daysLeft(item.expiresAt, Date.now());
        const thumb = el("div", { class: "thumb" }, [
            el("div", { class: "thumb-fallback" }, [championIcon(metadata, videoName(item.videoId), "size-72")]),
            el("div", { class: "thumb-tags" }, [el("span", { class: `kind-badge ${kind}`, text: KIND_TITLES[kind] })]),
        ]);
        if (item.thumbnail) {
            const img = el("img", { class: "thumb-img", src: convertFileSrc(item.thumbnail), alt: "" });
            img.addEventListener("load", () => thumb.classList.add("has-image"), { once: true });
            thumb.prepend(img);
        }

        const restore = el("button", { type: "button", class: "btn", text: "元に戻す" });
        restore.addEventListener("click", async () => {
            restore.disabled = true;
            try {
                const videoId = await commands.restoreFromTrash(item.id);
                await this.show();
                await this.onRestored(videoId);
            } catch (error) {
                modal.message("元に戻せませんでした", String(error));
                restore.disabled = false;
            }
        });
        const remove = el("button", { type: "button", class: "btn danger", text: "完全に削除" });
        remove.addEventListener("click", () => {
            modal.confirm("完全に削除しますか？", `「${videoName(item.videoId)}」を完全に削除します。元には戻せません。`, "完全に削除", async () => {
                await commands.deleteFromTrash(item.id);
                await this.show();
            });
        });

        return el("div", { class: "card trash-card" }, [
            thumb,
            el("div", { class: "card-body" }, [
                el("strong", { class: "card-name", text: videoName(item.videoId), title: videoName(item.videoId) }),
                el("span", { class: "muted small", text: left === 0 ? "まもなく完全に削除されます" : `あと${left}日で完全に削除` }),
                el("div", { class: "trash-actions" }, [restore, remove]),
            ]),
        ]);
    }
}
