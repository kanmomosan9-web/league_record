import { invoke } from "@tauri-apps/api/core";

export type AppEvent =
    | { type: "RecordingsChanged"; payload: null }
    | { type: "MetadataChanged"; payload: string[] }
    | { type: "MarkerflagsChanged"; payload: null };

export type MarkerFlags = {
    kill: boolean;
    death: boolean;
    assist: boolean;
    structure: boolean;
    dragon: boolean;
    herald: boolean;
    atakhan: boolean;
    baron: boolean;
};

export type MatchId = { gameId: number; platformId: string };
export type Queue = { id: number; name: string; isRanked: boolean };
export type TftStatus = {
    running: boolean;
    window: boolean;
    source: string | null;
    api: string;
    phase: string | null;
    gameId: number | null;
    recording: boolean;
    lastResult: string | null;
    notes: string[];
};
export type TftResult = { placement: number | null; level: number | null; players: number | null };
export type Player = { gameName: string; tagLine: string; summonerId?: number | null };
export type Position = { x: number; y: number };
export type Team = "BLUE" | "RED";
export type LaneType = "TOP_LANE" | "MID_LANE" | "BOT_LANE";
export type TowerType = "OUTER_TURRET" | "INNER_TURRET" | "BASE_TURRET" | "NEXUS_TURRET";
export type BuildingType =
    | { buildingType: "INHIBITOR_BUILDING"; lane_type: LaneType }
    | { buildingType: "TOWER_BUILDING"; lane_type: LaneType; tower_type: TowerType };
export type DragonType =
    | "FIRE_DRAGON"
    | "EARTH_DRAGON"
    | "WATER_DRAGON"
    | "AIR_DRAGON"
    | "HEXTECH_DRAGON"
    | "CHEMTECH_DRAGON"
    | "ELDER_DRAGON";
export type MonsterType =
    | { monsterType: "HORDE" }
    | { monsterType: "RIFTHERALD" }
    | { monsterType: "ATAKHAN" }
    | { monsterType: "BARON_NASHOR" }
    | { monsterType: "DRAGON"; monsterSubType: DragonType };

export type GameEvent = (
    | {
          ChampionKill: {
              victim_id: number;
              killer_id: number;
              assisting_participant_ids: number[];
              position: Position;
          };
      }
    | {
          BuildingKill: {
              team_id: Team;
              killer_id: number;
              building_type: BuildingType;
              assisting_participant_ids: number[];
          };
      }
    | {
          EliteMonsterKill: {
              killer_id: number;
              monster_type: MonsterType;
              assisting_participant_ids: number[];
          };
      }
) & { timestamp: number };

export type Stats = {
    kills: number;
    deaths: number;
    assists: number;
    largestMultiKill: number;
    totalMinionsKilled: number;
    neutralMinionsKilled: number;
    visionScore: number;
    gameEndedInEarlySurrender: boolean;
    gameEndedInSurrender: boolean;
    win: boolean;
};

export type GameMetadata = {
    favorite: boolean;
    matchId: MatchId;
    ingameTimeRecStartOffset: number;
    highlights?: number[];
    audioTracks?: string[];
    queue: Queue;
    player: Player;
    championName: string;
    championId?: number | null;
    stats: Stats;
    participantId: number;
    events: GameEvent[];
    tft?: TftResult | null;
};

export type Deferred = {
    favorite: boolean;
    matchId: MatchId;
    ingameTimeRecStartOffset: number;
    highlights?: number[];
    audioTracks?: string[];
};

export type NoData = { favorite: boolean; audioTracks?: string[] };

export type MetadataFile = { Metadata: GameMetadata } | { Deferred: Deferred } | { NoData: NoData };

export type Recording = {
    videoId: string;
    metadata: MetadataFile | null;
    hasHighlight: boolean;
    recordedAt: number;
    kind: VideoKind;
    sourceVideoId: string | null;
    highlightVideoId: string | null;
    size: number;
};

export type Thumbnail = { path: string; duration: number };

export type RecordingStatus = { recording: boolean; manual: boolean; elapsed: number };
export type CaptureTarget =
    | { kind: "game" }
    | { kind: "monitor"; id: string; name: string }
    | { kind: "window"; hwnd: number; title: string };
export type MonitorInfo = { id: string; name: string; width: number; height: number; primary: boolean };
export type WindowInfo = { hwnd: number; title: string; exe: string };
export type CaptureTargets = { gameRunning: boolean; monitors: MonitorInfo[]; windows: WindowInfo[] };
export type TrashItem = {
    id: string;
    videoId: string;
    deletedAt: number;
    expiresAt: number;
    thumbnail: string | null;
    metadata: MetadataFile | null;
};

export type VideoKind = "game" | "highlight" | "clip" | "discord";

export type StdResolution =
    | "1024x768p"
    | "1600x1200p"
    | "1280x1024p"
    | "1280x720p"
    | "1366x768p"
    | "1600x900p"
    | "1920x1080p"
    | "2560x1440p"
    | "3840x2160p"
    | "5120x2880p"
    | "1280x800p"
    | "1440x900p"
    | "1680x1050p"
    | "1920x1200p"
    | "2240x1400p"
    | "2560x1600p"
    | "2560x1080p"
    | "5120x2160p"
    | "2580x1080p"
    | "3440x1440p"
    | "3840x1600p"
    | "3840x1080p"
    | "5120x1440p"
    | "3840x1200p";

export type Settings = {
    markerFlags: MarkerFlags;
    checkForUpdates: boolean;
    debugLog: boolean;
    recordingsFolder: string;
    filenameFormat: string;
    encodingQuality: number;
    outputResolution: StdResolution | null;
    framerate: [number, number];
    recordAudio: "NONE" | "APPLICATION" | "SYSTEM" | "ALL";
    onlyRecordRanked: boolean;
    autostart: boolean;
    runAsAdmin: boolean;
    trashDays: number;
    maxRecordingAgeDays: number | null;
    maxRecordingsSizeGb: number | null;
    confirmDelete: boolean;
    hightlightHotkey: string | null;
    statusHotkey: string | null;
    recordGameAudio: boolean;
    recordMicrophone: boolean;
    recordApplications: string[];
    autoHighlight: boolean;
    highlightBeforeSecs: number;
    highlightAfterSecs: number;
    highlightKills: boolean;
    highlightAssists: boolean;
    highlightDeaths: boolean;
    highlightObjectives: boolean;
};

export type AudioTrackFile = { name: string; path: string };

export const commands = {
    getMarkerFlags: () => invoke<MarkerFlags>("get_marker_flags"),
    setMarkerFlags: (markerFlags: MarkerFlags) => invoke<void>("set_marker_flags", { markerFlags }),
    getRecordingsPath: () => invoke<string>("get_recordings_path"),
    getRecordingsSize: () => invoke<number>("get_recordings_size"),
    getRecordingsList: () => invoke<Recording[]>("get_recordings_list"),
    openRecordingsFolder: () => invoke<void>("open_recordings_folder"),
    deleteVideo: (videoId: string) => invoke<boolean>("delete_video", { videoId }),
    renameVideo: (videoId: string, newVideoId: string) => invoke<boolean>("rename_video", { videoId, newVideoId }),
    getMetadata: (videoId: string) => invoke<MetadataFile | null>("get_metadata", { videoId }),
    toggleFavorite: (videoId: string) => invoke<boolean | null>("toggle_favorite", { videoId }),
    confirmDelete: () => invoke<boolean>("confirm_delete"),
    disableConfirmDelete: () => invoke<void>("disable_confirm_delete"),
    getSettings: () => invoke<Settings>("get_settings"),
    setSettings: (newSettings: Settings) => invoke<void>("set_settings", { newSettings }),
    getAudioTracks: (videoId: string) => invoke<AudioTrackFile[]>("get_audio_tracks", { videoId }),
    getHighlight: (videoId: string) => invoke<string | null>("get_highlight", { videoId }),
    createHighlight: (videoId: string) => invoke<string | null>("create_highlight", { videoId }),
    showInFolder: (path: string) => invoke<void>("show_in_folder", { path }),
    isRecording: () => invoke<boolean>("is_recording"),
    checkBlackVideo: (videoId: string) => invoke<boolean>("check_black_video", { videoId }),
    exportVideo: (videoId: string, start: number | null, end: number | null, muted: number[]) =>
        invoke<string>("export_video", { videoId, start, end, muted }),
    getThumbnail: (videoId: string) => invoke<Thumbnail | null>("get_thumbnail", { videoId }),
    getRecordingStatus: () => invoke<RecordingStatus>("get_recording_status"),
    getCaptureTargets: () => invoke<CaptureTargets>("get_capture_targets"),
    startRecording: (target: CaptureTarget | null) => invoke<void>("start_recording", { target }),
    stopRecording: () => invoke<void>("stop_recording"),
    getTrash: () => invoke<TrashItem[]>("get_trash"),
    restoreFromTrash: (id: string) => invoke<string>("restore_from_trash", { id }),
    deleteFromTrash: (id: string) => invoke<boolean>("delete_from_trash", { id }),
    emptyTrash: () => invoke<boolean>("empty_trash"),
    compressForDiscord: (videoId: string, muted: number[]) => invoke<string>("compress_for_discord", { videoId, muted }),
    getTftStatus: () => invoke<TftStatus>("get_tft_status"),
};
