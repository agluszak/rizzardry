//! Music playlists (`data/music/<name>.mpl`, Whizzardry
//! `MusicPlaylist::Parse`): songs with weights, then pause settings.

pub use crate::content::music::Playlist;

pub fn read_playlist(text: &str) -> Playlist {
    let mut playlist = Playlist::default();
    let mut weighted = true;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('*') {
            continue;
        }
        if let Some(setting) = line.strip_prefix('#') {
            let Some((key, value)) = setting.split_once('=') else { continue };
            let value = value.trim().parse().unwrap_or(0);
            match key.trim().to_uppercase().as_str() {
                "PAUSEMIN" => playlist.pause_min = value,
                "PAUSEMAX" => playlist.pause_max = value,
                "PAUSECHANCE" => playlist.pause_chance = value,
                _ => {}
            }
            continue;
        }
        let (file, weight) = match line.split_once('(') {
            Some((file, rest)) => (file, rest.trim_end_matches(')').trim().parse().ok()),
            None => (line, None),
        };
        weighted &= weight.is_some();
        playlist.songs.push((file.trim().to_lowercase(), weight.unwrap_or(1)));
    }
    if !weighted {
        for (_, weight) in &mut playlist.songs {
            *weight = 1;
        }
    }
    playlist
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_monastery_playlist_reads_as_authored() {
        let text = "*comment\n\nUnderground.MP3(70)\nOutdoor Area.mp3(30) \n* vars\n#PAUSEMIN=50\n#PAUSEMAX=140\n#PAUSECHANCE=80\n";
        let playlist = read_playlist(text);
        assert_eq!(
            playlist.songs,
            [("underground.mp3".to_owned(), 70), ("outdoor area.mp3".to_owned(), 30)]
        );
        assert_eq!((playlist.pause_min, playlist.pause_max, playlist.pause_chance), (50, 140, 80));
        assert_eq!(
            read_playlist("A.MP3(70)\nB.MP3").songs,
            [("a.mp3".into(), 1), ("b.mp3".into(), 1)]
        );
    }
}
