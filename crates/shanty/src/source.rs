//! Where the music comes from: a Subsonic server that is signed in to, or a media server.

use std::sync::Arc;

use shanty_api::{MediaResponse, Result, Subsonic, models::Song, native::Native};

use crate::{
    folders::Library,
    items::Item,
    views::{self, Loaded, View},
};

#[derive(Clone)]
pub enum Source {
    Subsonic(Arc<Subsonic>),
    Media(Arc<Library>),
}

impl Source {
    pub fn subsonic(&self) -> Option<&Arc<Subsonic>> {
        match self {
            Self::Subsonic(api) => Some(api),
            Self::Media(_) => None,
        }
    }

    /// Fetches one page of a view. Blocks.
    pub fn load(&self, view: &View, native: Option<&Native>, library: Option<&str>, offset: u32) -> Result<Loaded> {
        match self {
            Self::Subsonic(api) => view.load(api, native, library, offset),
            Self::Media(media) => media.load(view, offset),
        }
    }

    /// Every song in a row. Blocks.
    pub fn songs_of(&self, item: &Item, library: Option<&str>) -> Result<Vec<Song>> {
        match (self, item) {
            (Self::Subsonic(api), _) => views::songs_of(item, api, library),
            (Self::Media(media), Item::Directory(d)) => media.songs(&d.id),
            (Self::Media(_), _) => Ok(item.song().cloned().into_iter().collect()),
        }
    }

    /// Fetches a song's file, to keep. Blocks.
    pub fn download(&self, song: &Song) -> Result<MediaResponse> {
        match self {
            Self::Subsonic(api) => api.download(if song.stream_id.is_empty() { &song.id } else { &song.stream_id }),
            Self::Media(media) => media.stream(song),
        }
    }
}
