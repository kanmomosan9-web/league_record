import type { GameEvent, GameMetadata, MarkerFlags, MetadataFile, Recording, VideoKind } from "./bindings";
import { el } from "./dom";

export type Kind = "kill" | "assist" | "death" | "objective" | "structure" | "mark";

export type TimelineEvent = {
    time: number;
    kind: Kind;
    label: string;
};

export const KIND_LABELS: Record<Kind, string> = {
    kill: "キル",
    assist: "アシスト",
    death: "デス",
    objective: "オブジェクト",
    structure: "建物",
    mark: "印",
};

const DRAGONS: Record<string, string> = {
    FIRE_DRAGON: "インファーナルドラゴン",
    EARTH_DRAGON: "マウンテンドラゴン",
    WATER_DRAGON: "オーシャンドラゴン",
    AIR_DRAGON: "クラウドドラゴン",
    HEXTECH_DRAGON: "ヘクステックドラゴン",
    CHEMTECH_DRAGON: "ケミテックドラゴン",
    ELDER_DRAGON: "エルダードラゴン",
};

function classify(event: GameEvent, participant: number): { kind: Kind; label: string } | null {
    if ("ChampionKill" in event) {
        const kill = event.ChampionKill;
        if (kill.killer_id === participant) return { kind: "kill", label: "キル" };
        if (kill.assisting_participant_ids.includes(participant)) return { kind: "assist", label: "アシスト" };
        if (kill.victim_id === participant) return { kind: "death", label: "デス" };
        return null;
    }
    if ("BuildingKill" in event) {
        const building = event.BuildingKill.building_type;
        const label = building.buildingType === "TOWER_BUILDING" ? "タワー破壊" : "インヒビター破壊";
        return { kind: "structure", label };
    }
    const monster = event.EliteMonsterKill.monster_type;
    switch (monster.monsterType) {
        case "HORDE":
            return { kind: "objective", label: "ヴォイドグラブ" };
        case "RIFTHERALD":
            return { kind: "objective", label: "リフトヘラルド" };
        case "ATAKHAN":
            return { kind: "objective", label: "アタカン" };
        case "BARON_NASHOR":
            return { kind: "objective", label: "バロン" };
        case "DRAGON":
            return { kind: "objective", label: DRAGONS[monster.monsterSubType] ?? "ドラゴン" };
        default:
            return null;
    }
}

const MULTI_KILL = ["", "", "ダブルキル", "トリプルキル", "クアドラキル", "ペンタキル"];

export function timeline(metadata: GameMetadata): TimelineEvent[] {
    const offset = metadata.ingameTimeRecStartOffset;
    const events: TimelineEvent[] = [];
    for (const event of metadata.events) {
        const result = classify(event, metadata.participantId);
        if (result) events.push({ time: event.timestamp / 1000 - offset, ...result });
    }
    for (const mark of metadata.highlights ?? []) {
        events.push({ time: mark / 1000 - offset, kind: "mark", label: "自分で付けた印" });
    }
    events.sort((a, b) => a.time - b.time);

    let streak = 0;
    let lastKill = -Infinity;
    for (const event of events) {
        if (event.kind !== "kill") continue;
        streak = event.time - lastKill <= 10 ? streak + 1 : 1;
        lastKill = event.time;
        if (streak >= 2) event.label = MULTI_KILL[Math.min(streak, 5)] ?? event.label;
    }
    return events.filter((event) => event.time >= 0);
}

export function kindEnabled(kind: Kind, flags: MarkerFlags): boolean {
    switch (kind) {
        case "kill":
            return flags.kill;
        case "assist":
            return flags.assist;
        case "death":
            return flags.death;
        case "structure":
            return flags.structure;
        case "objective":
            return flags.dragon || flags.herald || flags.baron || flags.atakhan;
        case "mark":
            return true;
        default:
            return true;
    }
}

export function toggleKind(kind: Kind, flags: MarkerFlags): MarkerFlags {
    const on = !kindEnabled(kind, flags);
    switch (kind) {
        case "kill":
            return { ...flags, kill: on };
        case "assist":
            return { ...flags, assist: on };
        case "death":
            return { ...flags, death: on };
        case "structure":
            return { ...flags, structure: on };
        case "objective":
            return { ...flags, dragon: on, herald: on, baron: on, atakhan: on };
        default:
            return flags;
    }
}

export function gameMetadata(file: MetadataFile | null): GameMetadata | null {
    return file && "Metadata" in file ? file.Metadata : null;
}

export function isFavorite(file: MetadataFile | null): boolean {
    if (!file) return false;
    if ("Metadata" in file) return file.Metadata.favorite;
    if ("Deferred" in file) return file.Deferred.favorite;
    return file.NoData.favorite;
}

export type Result = "win" | "loss" | "remake" | null;

export function isTft(metadata: GameMetadata | null): boolean {
    return Boolean(metadata?.tft);
}

export function result(metadata: GameMetadata | null): Result {
    if (!metadata) return null;
    if (metadata.tft) return metadata.tft.placement === null ? null : metadata.stats.win ? "win" : "loss";
    if (metadata.stats.gameEndedInEarlySurrender) return "remake";
    return metadata.stats.win ? "win" : "loss";
}

export const RESULT_LABELS: Record<Exclude<Result, null>, string> = {
    win: "勝利",
    loss: "敗北",
    remake: "リメイク",
};

export function outcomeLabel(metadata: GameMetadata | null): string | null {
    const outcome = result(metadata);
    if (!outcome) return null;
    const placement = metadata?.tft?.placement;
    return placement !== null && placement !== undefined ? `${placement}位` : RESULT_LABELS[outcome];
}

export function scoreLabel(metadata: GameMetadata): string {
    if (metadata.tft) return metadata.tft.placement !== null ? `${metadata.tft.placement}位` : "TFT";
    return `${metadata.stats.kills}/${metadata.stats.deaths}/${metadata.stats.assists}`;
}

export function detailLabel(metadata: GameMetadata): string {
    const tft = metadata.tft;
    if (!tft) return `${metadata.stats.kills} / ${metadata.stats.deaths} / ${metadata.stats.assists}`;
    const parts = [];
    if (tft.placement !== null) parts.push(tft.players ? `${tft.placement}位（${tft.players}人中）` : `${tft.placement}位`);
    if (tft.level !== null) parts.push(`レベル ${tft.level}`);
    return parts.length > 0 ? parts.join(" · ") : "順位データなし";
}

export function videoFolder(videoId: string): string {
    const slash = videoId.lastIndexOf("/");
    return slash >= 0 ? videoId.slice(0, slash + 1) : "";
}

export function videoName(videoId: string): string {
    const file = videoId.slice(videoFolder(videoId).length);
    const dot = file.lastIndexOf(".");
    return dot > 0 ? file.slice(0, dot) : file;
}

export const KIND_TITLES: Record<VideoKind, string> = {
    game: "フル録画",
    highlight: "ハイライト",
    clip: "クリップ",
    discord: "Discord用",
};

export function sizeLabel(bytes: number): string {
    if (bytes >= 1_000_000_000) return `${(bytes / 1_000_000_000).toFixed(2)} GB`;
    return `${(bytes / 1_000_000).toFixed(1)} MB`;
}

export function displayTitle(recording: Recording): string {
    return gameMetadata(recording.metadata)?.championName ?? videoName(recording.videoId);
}

export function queueName(metadata: GameMetadata): string {
    switch (metadata.queue.id) {
        case -1:
            return "練習ツール";
        case 0:
            return metadata.tft ? "TFT カスタム" : "カスタム";
        default:
            return metadata.queue.name || (metadata.tft ? "TFT" : `キュー ${metadata.queue.id}`);
    }
}

const ICON_BASE = "https://raw.communitydragon.org/latest/plugins/rcp-be-lol-game-data/global/default/v1/champion-icons";

export function championIcon(metadata: GameMetadata | null, fallback: string, sizeClass: string): HTMLElement {
    if (metadata?.tft) return el("span", { class: `champ-icon tft ${sizeClass}`, text: "TFT" });
    const name = metadata?.championName ?? fallback;
    const holder = el("span", { class: `champ-icon ${sizeClass}`, text: metadata ? name.slice(0, 1) : "?" });
    const id = metadata?.championId;
    if (id !== null && id !== undefined && id > 0) {
        const img = el("img", { src: `${ICON_BASE}/${id}.png`, alt: "" });
        img.addEventListener("load", () => holder.replaceChildren(img), { once: true });
    }
    return holder;
}
