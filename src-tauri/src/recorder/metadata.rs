use std::time::Duration;

use anyhow::{bail, Context, Result};
use riot_datatypes::lcu::{Game, Player, Stats};
use riot_datatypes::{Champion, MatchId, Queue, Timeline};
use riot_local_auth::Credentials;
use serde_json::Value;
use shaco::rest::LcuRestClient;
use tokio::{time::sleep, try_join};
use tokio_util::sync::CancellationToken;

use super::{GameEvent, GameMetadata, TftResult};
use crate::cancellable;

const TFT_QUEUES: &[i64] = &[1090, 1100, 1110, 1111, 1130, 1150, 1160, 1170, 1180, 1190, 1210, 1220, 6000, 6100];

pub fn is_tft_queue(id: i64) -> bool {
    TFT_QUEUES.contains(&id)
}

fn number(value: &Value, keys: &[&str]) -> Option<i64> {
    keys.iter().find_map(|key| {
        let field = value.get(*key)?;
        field
            .as_i64()
            .or_else(|| field.as_f64().map(|f| f as i64))
            .or_else(|| field.as_str().and_then(|s| s.parse().ok()))
    })
}

fn match_game_id(game: &Value) -> Option<i64> {
    let json = game.get("json").unwrap_or(game);
    number(json, &["game_id", "gameId"]).or_else(|| {
        game.get("metadata")
            .and_then(|m| m.get("match_id"))
            .and_then(Value::as_str)
            .and_then(|id| id.rsplit('_').next())
            .and_then(|id| id.parse().ok())
    })
}

pub fn tft_from_history(history: &Value, game_id: i64, puuid: &str) -> Option<(TftResult, Option<i64>)> {
    let games = history.get("games").and_then(Value::as_array).or_else(|| history.as_array())?;
    let game = games.iter().find(|game| match_game_id(game) == Some(game_id))?;
    let json = game.get("json").unwrap_or(game);
    let participants = json.get("participants").and_then(Value::as_array)?;
    let me = participants
        .iter()
        .find(|p| p.get("puuid").and_then(Value::as_str) == Some(puuid))?;
    Some((
        TftResult {
            placement: number(me, &["placement"]),
            level: number(me, &["level"]),
            players: Some(participants.len() as i64),
        },
        number(json, &["queue_id", "queueId"]),
    ))
}

pub fn tft_from_eog(eog: &Value, game_id: i64) -> Option<(TftResult, Option<i64>)> {
    if number(eog, &["gameId", "game_id"]) != Some(game_id) {
        return None;
    }
    let me = eog.get("localPlayer")?;
    let placement = number(me, &["ffaStanding", "placement", "standing"])?;
    Some((
        TftResult {
            placement: Some(placement),
            level: number(me, &["level"]),
            players: eog.get("players").and_then(Value::as_array).map(|p| p.len() as i64),
        },
        number(eog, &["queueId", "queue_id"]),
    ))
}

pub fn session_tft_queue(session: &Value, game_id: i64) -> Option<i64> {
    let data = session.get("gameData")?;
    if number(data, &["gameId"]) != Some(game_id) {
        return None;
    }
    let queue = data.get("queue")?;
    let id = number(queue, &["id"]).unwrap_or(-1);
    let mode = queue.get("gameMode").and_then(Value::as_str).unwrap_or_default();
    (mode.eq_ignore_ascii_case("TFT") || is_tft_queue(id)).then_some(id)
}

pub fn tft_won(result: &TftResult) -> bool {
    let cutoff = result.players.filter(|n| *n >= 2).map_or(4, |n| n / 2);
    result.placement.is_some_and(|p| p <= cutoff)
}

async fn tft_lookup(lcu: &LcuRestClient, game_id: i64) -> Option<(TftResult, Option<i64>)> {
    if let Ok(summoner) = lcu.get::<Value>("/lol-summoner/v1/current-summoner").await {
        if let Some(puuid) = summoner.get("puuid").and_then(Value::as_str).filter(|p| !p.is_empty()) {
            let path = format!("/lol-match-history/v1/products/tft/{puuid}/matches?begin=0&count=20");
            if let Ok(history) = lcu.get::<Value>(path).await {
                if let Some(found) = tft_from_history(&history, game_id, puuid) {
                    return Some(found);
                }
            }
        }
    }
    let eog = lcu.get::<Value>("/lol-end-of-game/v1/tft-eog-stats").await.ok()?;
    tft_from_eog(&eog, game_id)
}

async fn queue_info(lcu: &LcuRestClient, id: i64) -> Result<Queue> {
    Ok(match id {
        -1 => Queue {
            id: -1,
            name: "Practicetool".into(),
            is_ranked: false,
        },
        0 => Queue {
            id: 0,
            name: "Custom Game".into(),
            is_ranked: false,
        },
        id => lcu.get::<Queue>(format!("/lol-game-queues/v1/queues/{id}")).await?,
    })
}

async fn build_tft(
    lcu: &LcuRestClient,
    ingame_time_rec_start_offset: f64,
    match_id: MatchId,
    found: Option<(TftResult, Option<i64>)>,
    queue_hint: Option<i64>,
) -> Result<GameMetadata> {
    let player = lcu.get::<Player>("/lol-summoner/v1/current-summoner").await?;
    let (tft, queue_id) = match found {
        Some((tft, queue)) => (tft, queue.or(queue_hint)),
        None => (TftResult::default(), queue_hint),
    };
    let queue = match queue_id {
        Some(id) if id > 0 => queue_info(lcu, id).await.unwrap_or(Queue {
            id,
            name: "TFT".into(),
            is_ranked: id == 1100,
        }),
        id => Queue {
            id: id.unwrap_or(0),
            name: "TFT".into(),
            is_ranked: false,
        },
    };
    let stats = tft_stats(&tft);
    Ok(GameMetadata {
        favorite: false,
        match_id,
        ingame_time_rec_start_offset,
        highlights: vec![],
        audio_tracks: vec![],
        queue,
        player,
        champion_name: "TFT".into(),
        champion_id: None,
        stats,
        participant_id: 0,
        events: vec![],
        tft: Some(tft),
    })
}

pub fn tft_stats(tft: &TftResult) -> Stats {
    Stats {
        kills: 0,
        deaths: 0,
        assists: 0,
        largest_multi_kill: 0,
        neutral_minions_killed: 0,
        neutral_minions_killed_enemy_jungle: 0,
        neutral_minions_killed_team_jungle: 0,
        total_minions_killed: 0,
        vision_score: 0.0,
        vision_wards_bought_in_game: 0,
        wards_placed: 0,
        wards_killed: 0,
        game_ended_in_early_surrender: false,
        game_ended_in_surrender: false,
        win: tft_won(tft),
    }
}

async fn collect_tft(
    lcu: &LcuRestClient,
    ingame_time_rec_start_offset: f64,
    match_id: MatchId,
    queue_hint: Option<i64>,
    cancel_token: &CancellationToken,
) -> Result<GameMetadata> {
    let mut found = None;
    for _ in 0..45 {
        found = tft_lookup(lcu, match_id.game_id).await;
        if found.as_ref().is_some_and(|(tft, _)| tft.placement.is_some()) {
            break;
        }
        let cancelled = cancellable!(sleep(Duration::from_secs(1)), cancel_token, ());
        if cancelled {
            bail!("task cancelled (collect_tft)");
        }
    }
    build_tft(lcu, ingame_time_rec_start_offset, match_id, found, queue_hint).await
}

async fn lol_metadata(
    lcu: &LcuRestClient,
    ingame_time_rec_start_offset: f64,
    match_id: MatchId,
    player: Player,
    game: Game,
    timeline: Timeline,
) -> Result<Option<GameMetadata>> {
    if is_tft_queue(game.queue_id) {
        return Ok(None);
    }
    let queue = queue_info(lcu, game.queue_id).await?;

    let participant_id = game
        .participant_identities
        .iter()
        .find(|pi| pi.player == player)
        .map(|pi| pi.participant_id)
        .context("player not found in game info")?;

    let participant = game
        .participants
        .into_iter()
        .find(|p| p.participant_id == participant_id)
        .context("player participant_id not found in game info")?;

    let champion_name = match participant.champion_id {
        3147 => "Riven".into(),
        3151 => "Jinx".into(),
        3152 => "Leona".into(),
        3153 => "Seraphine".into(),
        3156 => "Briar".into(),
        3157 => "Yasuo".into(),
        3159 => "Aurora".into(),
        3678 => "Illaoi".into(),
        3947 => "Xayah".into(),
        _ => {
            lcu.get::<Champion>(format!(
                "/lol-champions/v1/inventories/{}/champions/{}",
                player.summoner_id.unwrap_or_default(),
                participant.champion_id
            ))
            .await?
            .name
        }
    };

    let events: Vec<GameEvent> = timeline
        .frames
        .into_iter()
        .flat_map(|frame| frame.events.into_iter().filter_map(|event| event.try_into().ok()))
        .collect();

    Ok(Some(GameMetadata {
        favorite: false,
        match_id,
        ingame_time_rec_start_offset,
        highlights: vec![],
        audio_tracks: vec![],
        queue,
        player,
        champion_name,
        champion_id: Some(participant.champion_id),
        stats: participant.stats,
        participant_id,
        events,
        tft: None,
    }))
}

pub async fn process_data(ingame_time_rec_start_offset: f64, match_id: MatchId) -> Result<GameMetadata> {
    let lcu = LcuRestClient::new()?;

    let lol = async {
        let (player, game) = try_join!(
            lcu.get::<Player>("/lol-summoner/v1/current-summoner"),
            lcu.get::<Game>(format!("/lol-match-history/v1/games/{}", match_id.game_id)),
        )?;
        let timeline = lcu
            .get::<Timeline>(format!("/lol-match-history/v1/game-timelines/{}", match_id.game_id))
            .await
            .unwrap_or_default();
        lol_metadata(&lcu, ingame_time_rec_start_offset, match_id.clone(), player, game, timeline).await
    };

    match lol.await {
        Ok(Some(metadata)) => Ok(metadata),
        Ok(None) => {
            let found = tft_lookup(&lcu, match_id.game_id).await;
            build_tft(&lcu, ingame_time_rec_start_offset, match_id, found, None).await
        }
        Err(e) => match tft_lookup(&lcu, match_id.game_id).await {
            Some(found) => build_tft(&lcu, ingame_time_rec_start_offset, match_id, Some(found), None).await,
            None => Err(e),
        },
    }
}

pub async fn process_data_with_retry(
    ingame_time_rec_start_offset: f64,
    match_id: MatchId,
    credentials: &Credentials,
    cancel_token: &CancellationToken,
) -> Result<GameMetadata> {
    let lcu = LcuRestClient::from(credentials);

    if let Ok(session) = lcu.get::<Value>("/lol-gameflow/v1/session").await {
        if let Some(queue) = session_tft_queue(&session, match_id.game_id) {
            return collect_tft(&lcu, ingame_time_rec_start_offset, match_id, Some(queue), cancel_token).await;
        }
    }

    let mut player_info = None;
    let mut timeline_data = None;
    for attempt in 0..60 {
        player_info = try_join!(
            lcu.get::<Player>("/lol-summoner/v1/current-summoner"),
            lcu.get::<Game>(format!("/lol-match-history/v1/games/{}", match_id.game_id)),
        )
        .ok();

        timeline_data = lcu
            .get::<Timeline>(format!("/lol-match-history/v1/game-timelines/{}", match_id.game_id))
            .await
            .ok();

        if player_info.is_some() && timeline_data.is_some() {
            break;
        }

        if player_info.is_none() && attempt % 5 == 4 {
            if let Some(found) = tft_lookup(&lcu, match_id.game_id).await {
                return build_tft(&lcu, ingame_time_rec_start_offset, match_id, Some(found), None).await;
            }
        }

        let cancelled = cancellable!(sleep(Duration::from_secs(1)), cancel_token, ());
        if cancelled {
            bail!("task cancelled (process_data)");
        }
    }

    let Some((player, game)) = player_info else {
        if let Some(found) = tft_lookup(&lcu, match_id.game_id).await {
            return build_tft(&lcu, ingame_time_rec_start_offset, match_id, Some(found), None).await;
        }
        bail!("unable to collect game data")
    };
    let timeline = timeline_data.unwrap_or_default();
    let queue_id = game.queue_id;

    match lol_metadata(&lcu, ingame_time_rec_start_offset, match_id.clone(), player, game, timeline).await? {
        Some(metadata) => Ok(metadata),
        None => collect_tft(&lcu, ingame_time_rec_start_offset, match_id, Some(queue_id), cancel_token).await,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{session_tft_queue, tft_from_eog, tft_from_history, tft_won};
    use crate::recorder::TftResult;

    #[test]
    fn reads_tft_match_history() {
        let history = json!({
            "active_puuid": "me",
            "games": [
                { "json": { "game_id": 111, "queue_id": 1100, "participants": [] } },
                { "metadata": { "match_id": "JP1_222" }, "json": { "queue_id": 1100, "participants": [
                    { "puuid": "other", "placement": 1, "level": 9 },
                    { "puuid": "me", "placement": 3, "level": 8 }
                ] } }
            ]
        });
        let (tft, queue) = tft_from_history(&history, 222, "me").unwrap();
        assert_eq!(tft, TftResult { placement: Some(3), level: Some(8), players: Some(2) });
        assert_eq!(queue, Some(1100));
        assert!(tft_from_history(&history, 333, "me").is_none());
    }

    #[test]
    fn reads_tft_end_of_game() {
        let eog = json!({ "gameId": 5, "queueId": 1090, "localPlayer": { "ffaStanding": 6, "level": 7 }, "players": [{}, {}, {}, {}, {}, {}, {}, {}] });
        let (tft, queue) = tft_from_eog(&eog, 5).unwrap();
        assert_eq!(tft.placement, Some(6));
        assert_eq!(tft.players, Some(8));
        assert_eq!(queue, Some(1090));
        assert!(tft_from_eog(&eog, 6).is_none());
    }

    #[test]
    fn detects_tft_session() {
        let session = json!({ "gameData": { "gameId": 9, "queue": { "id": 1160, "gameMode": "TFT" } } });
        assert_eq!(session_tft_queue(&session, 9), Some(1160));
        assert_eq!(session_tft_queue(&session, 8), None);
        let lol = json!({ "gameData": { "gameId": 9, "queue": { "id": 420, "gameMode": "CLASSIC" } } });
        assert_eq!(session_tft_queue(&lol, 9), None);
    }

    #[test]
    fn top_half_counts_as_win() {
        let won = |placement, players| tft_won(&TftResult { placement, level: None, players });
        assert!(won(Some(4), Some(8)));
        assert!(!won(Some(5), Some(8)));
        assert!(won(Some(2), Some(4)));
        assert!(!won(None, Some(8)));
    }
}
