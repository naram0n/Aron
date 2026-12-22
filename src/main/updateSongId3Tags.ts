import path from 'path';
import { readFile } from 'fs/promises';
import { statSync } from 'fs';
import NodeID3 from 'node-id3';
import sharp from 'sharp';

import {
  DEFAULT_FILE_URL,
  getAlbumsData,
  getArtistsData,
  getSongsData,
  setAlbumsData,
  setArtistsData,
  setSongsData
} from './filesystem';
import {
  getArtistArtworkPath,
  getSongArtworkPath,
  removeDefaultAppProtocolFromFilePath
} from './fs/resolveFilePaths';
import {
  dataUpdateEvent,
  getCurrentSongPath,
  getSongsOutsideLibraryData,
  sendMessageToRenderer,
  updateSongsOutsideLibraryData
} from './main';
import { generateRandomId } from './utils/randomId';
import { createTempArtwork, removeArtwork, storeArtworks } from './other/artworks';
import sendSongID3Tags from './core/sendSongId3Tags';
import { isSongBlacklisted } from './utils/isBlacklisted';
import isPathAWebURL from './utils/isPathAWebUrl';

import { appPreferences } from '../../package.json';
import logger from './logger';

const { metadataEditingSupportedExtensions } = appPreferences;

type PendingMetadataUpdates = {
  songPath: string;
  tags: NodeID3.Tags;
  sendUpdatedData?: boolean;
  isKnownSource?: boolean;
};

const pendingMetadataUpdates = new Map<string, PendingMetadataUpdates>();

export const isMetadataUpdatesPending = (songPath: string) => pendingMetadataUpdates.has(songPath);

export const savePendingMetadataUpdates = (currentSongPath = '', forceSave = false) => {
  if (pendingMetadataUpdates.size === 0) return logger.debug('No pending metadata updates found.');

  logger.debug(`Started saving pending metadata updates.`, {
    pendingSongs: pendingMetadataUpdates.keys
  });

  const entries = pendingMetadataUpdates.entries();

  for (const [songPath, pendingMetadata] of entries) {
    const isACurrentlyPlayingSong = songPath === currentSongPath;

    if (forceSave || !isACurrentlyPlayingSong) {
      try {
        NodeID3.update(pendingMetadata.tags, songPath);

        logger.info(
          `Successfully saved pending metadata updates of '${pendingMetadata.tags.title}'.`,
          { songPath }
        );
        sendMessageToRenderer({
          messageCode: 'PENDING_METADATA_UPDATES_SAVED',
          data: { title: pendingMetadata.tags.title }
        });
        dataUpdateEvent('songs/artworks');
        dataUpdateEvent('songs/updatedSong');
        dataUpdateEvent('artists');
        dataUpdateEvent('albums');
        pendingMetadataUpdates.delete(songPath);
      } catch (error) {
        logger.error(`Failed to save pending metadata update of a song. `, { error, songPath });
      }

      try {
        const stats = statSync(songPath);
        if (stats?.mtime) {
          const modifiedDate = stats.mtime.getTime();
          if (isACurrentlyPlayingSong) return { modifiedDate };

          const songs = getSongsData();

          for (const song of songs) {
            if (song.path === songPath) song.modifiedDate = modifiedDate;
          }
          setSongsData(songs);
          dataUpdateEvent('songs/updatedSong');
        }
      } catch (error) {
        logger.error(`FAILED TO GET SONG STATS AFTER UPDATING THE SONG WITH NEWER METADATA.`, {
          error
        });
      }
    }
  }
  return undefined;
};

const addMetadataToPendingQueue = (data: PendingMetadataUpdates) => {
  // Kept to be saved later
  pendingMetadataUpdates.set(data.songPath, data);
  const currentSongPath = getCurrentSongPath();

  const isACurrentlyPlayingSong = data.songPath === currentSongPath;
  if (!isACurrentlyPlayingSong) return savePendingMetadataUpdates(currentSongPath, true);

  return undefined;
};

export const fetchArtworkBufferFromURL = async (url: string) => {
  try {
    const res = await fetch(url);
    if (res.ok && res.body) return Buffer.from(await res.arrayBuffer());

    logger.warn(`Error occurred when fetching artwork from url.`, {
      status: res.status,
      statusText: res.statusText,
      url
    });

    return undefined;
  } catch (error) {
    logger.error('Error occurred when fetching artwork from url', { error, url });
    return undefined;
  }
};

export const generateLocalArtworkBuffer = (filePath: string) =>
  readFile(filePath).catch((err) => {
    logger.error(`Error occurred when trying to generate buffer of the song artwork.`, {
      err,
      filePath
    });
    return undefined;
  });

const generateArtworkBuffer = async (artworkPath?: string) => {
  if (artworkPath) {
    const isArtworkPathAWebURL = isPathAWebURL(artworkPath || '');

    if (isArtworkPathAWebURL) {
      const onlineArtworkBuffer = await fetchArtworkBufferFromURL(artworkPath).catch((err) => {
        return logger.warn(`Failed to fetch online artwork buffer newly added to the song.`, {
          err,
          artworkPath
        });
      });
      return onlineArtworkBuffer;
    }
    const localArtworkBuffer = await generateLocalArtworkBuffer(artworkPath);
    return localArtworkBuffer;
  }
  return undefined;
};

const parseImgDataForNodeID3 = async (
  artworkPaths: ArtworkPaths,
  artworkBuffer?: Buffer | void
): Promise<
  | {
      mime: string;
      type: {
        id: number;
        name?: string | undefined;
      };
      description: string;
      imageBuffer: Buffer;
    }
  | undefined
> => {
  if (artworkPaths.isDefaultArtwork) return undefined;

  if (artworkBuffer) {
    const pngBuffer = await sharp(artworkBuffer).toFormat('png').toBuffer();

    if (pngBuffer) {
      return {
        type: { id: 1 },
        mime: 'image/png',
        description: 'artwork',
        imageBuffer: pngBuffer
      };
    }
  }
  return undefined;
};

const manageArtistDataUpdates = (
  artists: SavableArtist[],
  newSongData: SongTags,
  prevSongData: SavableSongData
) => {
  // these artists should be created as new artists.
  const artistsWithoutIds = Array.isArray(newSongData.artists)
    ? newSongData.artists.filter((artist) => typeof artist.artistId !== 'string')
    : [];
  // these artists are available in the library but may not be in the initial song data.
  const artistsWithIds = Array.isArray(newSongData.artists)
    ? newSongData.artists.filter((artist) => typeof artist.artistId === 'string')
    : [];
  //  these artists are available in the library and recently unlinked from the song.
  const unlinkedArtists =
    Array.isArray(artistsWithIds) && Array.isArray(prevSongData.artists)
      ? prevSongData.artists.length > 0 && artistsWithIds.length === 0
        ? prevSongData.artists
        : prevSongData.artists.filter(
            (a) => !artistsWithIds?.some((b) => a.artistId === b.artistId)
          )
      : [];
  // these artists are available in the library and already linked to the song.
  const linkedArtists =
    artistsWithIds.length > 0 && Array.isArray(prevSongData.artists)
      ? artistsWithIds.filter((a) => prevSongData.artists?.some((b) => a.artistId === b.artistId))
      : [];
  //  these artists are available in the library and recently linked to the song.
  const newlyLinkedArtists =
    artistsWithIds.length > 0 && Array.isArray(prevSongData.artists)
      ? artistsWithIds.filter((a) => !prevSongData.artists?.some((b) => a.artistId === b.artistId))
      : [];

  prevSongData.artists = [];

  if (artistsWithoutIds.length > 0) {
    logger.debug(`User created ${artistsWithoutIds.length} no of artists when updating a song.`, {
      artistsWithoutIds
    });
    for (let e = 0; e < artistsWithoutIds.length; e += 1) {
      const artistData = artistsWithoutIds[e];
      const songArtworkPaths = getSongArtworkPath(
        prevSongData.songId,
        prevSongData.isArtworkAvailable
      );
      const newArtist: SavableArtist = {
        artistId: generateRandomId(),
        name: artistData.name,
        songs: [{ songId: prevSongData.songId, title: prevSongData.title }],
        artworkName: songArtworkPaths.isDefaultArtwork
          ? undefined
          : path.basename(songArtworkPaths.artworkPath)
      };
      prevSongData?.artists.push({
        artistId: newArtist.artistId,
        name: artistData.name
      });
      artists.push(newArtist);
    }
  }
  if (unlinkedArtists.length > 0) {
    for (let i = 0; i < artists.length; i += 1) {
      if (
        unlinkedArtists.some((unlinkedArtist) => unlinkedArtist.artistId === artists[i].artistId)
      ) {
        if (artists[i].songs.length === 1 && artists[i].songs[0].songId === prevSongData.songId) {
          logger.debug(
            `'${artists[i].name}' got removed because user removed the only link it has with a song.`,
            { artistId: artists[i].artistId }
          );
          artists.splice(i, 1);
        } else {
          artists[i].songs = artists[i].songs.filter((s) => s.songId !== prevSongData.songId);
        }
      }
    }
  }
  if (linkedArtists.length > 0 || newlyLinkedArtists.length > 0) {
    if (newlyLinkedArtists.length > 0) {
      for (let p = 0; p < artists.length; p += 1) {
        for (let q = 0; q < newlyLinkedArtists.length; q += 1) {
          if (artists[p].artistId === newlyLinkedArtists[q].artistId) {
            artists[p].songs.push({
              title: prevSongData.title,
              songId: prevSongData.songId
            });
          }
        }
      }
    }
    const availArtists = linkedArtists.concat(newlyLinkedArtists);
    prevSongData.artists.push(
      ...availArtists.map((artist) => {
        if (artist.artistId === undefined)
          logger.warn(`Artist without an id found.`, { ARTIST_NAME: artist.name });
        return {
          artistId: artist.artistId as string,
          name: artist.name
        };
      })
    );
  }

  const updatedArtists = artists.filter((artist) => artist.songs.length > 0);
  return {
    updatedArtists,
    artistsWithIds,
    artistsWithoutIds,
    unlinkedArtists,
    linkedArtists,
    newlyLinkedArtists
  };
};

const manageAlbumDataUpdates = (
  albums: SavableAlbum[],
  prevSongData: SavableSongData,
  newSongData: SongTags,
  songArtworkPaths: ArtworkPaths
) => {
  const { songId } = prevSongData;
  if (newSongData.album) {
    // album is newly created or available in the library.
    if (newSongData.album.albumId) {
      // album in the song is available in the library.
      if (prevSongData.album?.albumId !== newSongData.album.albumId) {
        // song album changed to some other album in the library.
        for (let i = 0; i < albums.length; i += 1) {
          if (albums[i].albumId === prevSongData.album?.albumId) {
            albums[i].songs = albums[i].songs.filter((z) => z.songId !== songId);
          }
          if (albums[i].albumId === newSongData.album.albumId) {
            // ? These lines are removed because album artists will only be changed if the albumArtist is changed.
            // if (prevSongData.artists && albums[i].artists) {
            //   albums[i].artists = albums[i].artists?.filter(
            //     (d) =>
            //       !prevSongData.artists?.some((e) => e.artistId === d.artistId),
            //   );
            // }
            // if (newSongData.artists) {
            //   albums[i].artists?.push(
            //     ...newSongData.artists.map((x) => ({
            //       name: x.name,
            //       artistId: x.artistId as string,
            //     })),
            //   );
            // }
            albums[i].songs.push({ title: prevSongData.title, songId });
            prevSongData.album = {
              name: albums[i].title,
              albumId: albums[i].albumId
            };
          }
        }
      }
      // song album hasn't changed.
    } else {
      // user created a new album for the song.
      for (let c = 0; c < albums.length; c += 1) {
        if (albums[c].albumId === prevSongData.album?.albumId) {
          albums[c].songs = albums[c].songs.filter((z) => z.songId !== songId);
        }
      }
      const newAlbum: SavableAlbum = {
        albumId: generateRandomId(),
        title: newSongData.album.title,
        songs: [{ title: newSongData.title, songId }],
        artworkName: path.basename(songArtworkPaths.artworkPath),
        artists: prevSongData.albumArtists || prevSongData.artists
      };
      prevSongData.album = { albumId: newAlbum.albumId, name: newAlbum.title };
      albums.push(newAlbum);
    }
  }
  // this means the song has no album or user deleted the previous album.
  else if (prevSongData.album?.albumId) {
    // song previously had an album but the user removed it.
    for (let c = 0; c < albums.length; c += 1) {
      if (albums[c].albumId === prevSongData.album?.albumId) {
        if (albums[c].songs.length === 1 && albums[c].songs[0].songId === songId) {
          albums.splice(c, 1);
        } else {
          albums[c].songs = albums[c].songs.filter((d) => d.songId !== prevSongData.songId);
        }
        prevSongData.album = undefined;
      }
    }
  }
  // song didn't have any album before
  const updatedAlbums = albums.filter((album) => album.songs.length > 0);
  return { updatedAlbums, updatedSongData: prevSongData };
};

const manageArtworkUpdates = async (prevSongData: SavableSongData, newSongData: SongTags) => {
  const { songId } = prevSongData;
  const newArtworkPath = newSongData.artworkPath
    ? removeDefaultAppProtocolFromFilePath(newSongData.artworkPath)
    : undefined;
  let isArtworkChanged = false;

  const artworkBuffer = await generateArtworkBuffer(newArtworkPath);

  const songPrevArtworkPaths = getSongArtworkPath(
    prevSongData.songId,
    prevSongData.isArtworkAvailable,
    false,
    true
  );

  if (songPrevArtworkPaths.artworkPath !== newArtworkPath) {
    logger.debug(`User changed the artwork of the song`, { songId });
    isArtworkChanged = true;
    // check whether song had an artwork before
    if (prevSongData.isArtworkAvailable) {
      // had an artwork before
      prevSongData.isArtworkAvailable = false;

      await removeArtwork(songPrevArtworkPaths).catch((err) => {
        logger.error(`Failed to remove the artwork of a song`, { err, songId });
        throw err;
      });
    }
    if (artworkBuffer) {
      const artworkPaths = await storeArtworks(songId, 'songs', artworkBuffer);
      if (artworkPaths) {
        prevSongData.isArtworkAvailable = !artworkPaths.isDefaultArtwork;
      }
    }
  }
  return {
    songPrevArtworkPaths,
    artworkBuffer,
    updatedSongData: prevSongData,
    isArtworkChanged
  };
};

const manageArtworkUpdatesOfSongsFromUnknownSource = async (
  prevSongTags: SongTags,
  newSongTags: SongTags
) => {
  const oldArtworkPath = prevSongTags.artworkPath
    ? removeDefaultAppProtocolFromFilePath(prevSongTags.artworkPath)
    : undefined;
  const newArtworkPath = newSongTags.artworkPath
    ? removeDefaultAppProtocolFromFilePath(newSongTags.artworkPath)
    : undefined;

  if (oldArtworkPath && newArtworkPath) {
    if (oldArtworkPath === newArtworkPath) {
      // artwork didn't change
      return { artworkPath: newArtworkPath };
    }
    // song previously had an artwork and user changed it with a new artwork
    const artworkBuffer = await generateArtworkBuffer(newArtworkPath);
    const artworkPath = artworkBuffer ? await createTempArtwork(artworkBuffer) : undefined;

    return { artworkPath, artworkBuffer };
  }
  if (typeof oldArtworkPath === 'string' && newArtworkPath === undefined) {
    // user removed the song artwork
    return { artworkPath: undefined };
  }
  if (typeof newArtworkPath === 'string' && oldArtworkPath === undefined) {
    // song didn't have an artwork but user added a new song artwork
    const artworkBuffer = await generateArtworkBuffer(newArtworkPath);
    const artworkPath = artworkBuffer ? await createTempArtwork(artworkBuffer) : undefined;

    return { artworkPath, artworkBuffer };
  }

  return { artworkPath: undefined };
};

const updateSongId3TagsOfUnknownSource = async (
  songPath: string,
  newSongTags: SongTags,
  sendUpdatedData: boolean
) => {
  const pathExt = path.extname(songPath).replace(/\W/, '');
  const isASupporedFormat = metadataEditingSupportedExtensions.includes(pathExt);

  if (!isASupporedFormat) {
    logger.warn(
      `Metadata cannot be saved because current song extension (${pathExt}) is not supported for modifying metadata.`,
      { songPath }
    );
    return sendMessageToRenderer({
      messageCode: 'SONG_EXT_NOT_SUPPORTED_FOR_METADATA_UPDATES',
      data: { ext: pathExt }
    });
  }

  const songsOutsideLibraryData = getSongsOutsideLibraryData();

  for (const songOutsideLibraryData of songsOutsideLibraryData) {
    if (songOutsideLibraryData.path === songPath) {
      const songPathWithoutDefaultUrl = removeDefaultAppProtocolFromFilePath(songPath);

      const oldSongTags = await sendSongID3Tags(songPath, false);

      // ?  /////////// ARTWORK DATA FOR SONGS FROM UNKNOWN SOURCES /////////////////

      const { artworkPath, artworkBuffer } = await manageArtworkUpdatesOfSongsFromUnknownSource(
        oldSongTags,
        newSongTags
      );
      songOutsideLibraryData.artworkPath = artworkPath;

      updateSongsOutsideLibraryData(songOutsideLibraryData.songId, songOutsideLibraryData);

      const id3Tags: NodeID3.Tags = {
        title: newSongTags.title,
        artist: newSongTags.artists?.map((artist) => artist.name).join(', '),
        album: newSongTags.album?.title,
        composer: newSongTags.composer,
        trackNumber: newSongTags.trackNumber?.toString(),
        year: newSongTags.releasedYear ? `${newSongTags.releasedYear}` : undefined,
        image: artworkPath ? removeDefaultAppProtocolFromFilePath(artworkPath) : undefined
      };

      // Kept to be saved later
      addMetadataToPendingQueue({
        songPath: songPathWithoutDefaultUrl,
        tags: id3Tags,
        isKnownSource: false,
        sendUpdatedData
      });

      if (sendUpdatedData) {
        const updatedData: AudioPlayerData = {
          songId: songOutsideLibraryData.songId,
          title: newSongTags.title,
          artists: newSongTags.artists?.map((artist) => ({
            ...artist,
            artistId: ''
          })),
          album: newSongTags.album
            ? {
                albumId: newSongTags.album?.albumId || '',
                name: newSongTags.album.title
              }
            : undefined,
          artwork: artworkBuffer ? Buffer.from(artworkBuffer).toString('base64') : undefined,
          artworkPath: artworkPath ? path.join(DEFAULT_FILE_URL, artworkPath) : undefined,
          duration: newSongTags.duration,
          path: songOutsideLibraryData.path,
          isKnownSource: false,
          isBlacklisted: isSongBlacklisted(
            songOutsideLibraryData.songId,
            songOutsideLibraryData.path
          )
        };

        return updatedData;
      }
    }
  }
  return undefined;
};

const updateSongId3Tags = async (
  songIdOrPath: string,
  tags: SongTags,
  sendUpdatedData = false,
  isKnownSource = true
) => {
  const songs = getSongsData();
  let artists = getArtistsData();
  let albums = getAlbumsData();

  const result: UpdateSongDataResult = { success: false };

  if (!isKnownSource) {
    try {
      const data = await updateSongId3TagsOfUnknownSource(songIdOrPath, tags, sendUpdatedData);
      if (data) result.updatedData = data;
      result.success = true;

      return result;
    } catch (error) {
      logger.error('Failed to update id3 tags of a song from unknown source.', {
        error,
        songIdOrPath,
        sendUpdatedData
      });
      return result;
    }
  }

  if (Array.isArray(songs) && songs.length > 0) {
    const songId = songIdOrPath;
    for (let x = 0; x < songs.length; x += 1) {
      if (songs[x].songId === songId) {
        try {
          logger.debug(`Started the song data updating procees of the song '${songId}'`);
          let song = songs[x];

          // / / / / / SONG TITLE / / / / / / /
          song.title = tags.title;

          // / / / / / SONG YEAR / / / / / / /
          song.year = tags.releasedYear;

          // / / / / / SONG ARTWORK / / / / / / /
          const updatedArtworkData = await manageArtworkUpdates(song, tags);
          const { artworkBuffer, songPrevArtworkPaths } = updatedArtworkData;
          song = updatedArtworkData.updatedSongData;

          // / / / / / SONG ARTISTS / / / / / / /
          const { updatedArtists } = manageArtistDataUpdates(artists, tags, song);
          artists = updatedArtists;

          // / / / / / SONG ALBUM / / / / / /
          const updatedAlbumData = manageAlbumDataUpdates(albums, song, tags, songPrevArtworkPaths);
          albums = updatedAlbumData.updatedAlbums;
          song = updatedAlbumData.updatedSongData;

          // / / / / / / / SONG TRACK NUMBER / / / / / / /
          song.trackNo = tags.trackNumber;

          // / / / / / SONG FILE UPDATE PROCESS AND UPDATE FINALIZATION / / / / / /
          const artworkPaths = getSongArtworkPath(song.songId, song.isArtworkAvailable, true);

          // Frames left out here, such as genre and lyrics, are kept as they are in the file.
          const id3Tags: NodeID3.Tags = {
            title: tags.title,
            artist: tags.artists?.map((artist) => artist.name).join(', '),
            album: tags.album?.title,
            composer: tags.composer,
            trackNumber: tags.trackNumber?.toString(),
            year: tags.releasedYear ? `${tags.releasedYear}` : undefined,
            image: await parseImgDataForNodeID3(artworkPaths, artworkBuffer)
          };

          // Kept to be saved later
          const updatedData = addMetadataToPendingQueue({
            songPath: song.path,
            tags: id3Tags,
            isKnownSource: true,
            sendUpdatedData
          });

          if (updatedData) {
            song.modifiedDate = updatedData.modifiedDate;
          }

          songs[x] = song;
          setSongsData(songs);
          setArtistsData(artists);
          setAlbumsData(albums);

          dataUpdateEvent('songs/artworks', [songId]);
          dataUpdateEvent('songs/updatedSong', [songId]);
          dataUpdateEvent('artists');
          dataUpdateEvent('albums');

          result.success = true;

          if (sendUpdatedData) {
            const songArtists = artists
              .filter((z) => song.artists?.some((y) => y.artistId === z.artistId))
              .map((z) => ({
                artistId: z.artistId,
                name: z.name,
                artworkPath: getArtistArtworkPath(z.artworkName).artworkPath,
                onlineArtworkPaths: z.onlineArtworkPaths
              }));

            const data: AudioPlayerData = {
              songId,
              title: song.title,
              artists: songArtists,
              album: song.album,
              artwork: artworkBuffer ? Buffer.from(artworkBuffer).toString('base64') : undefined,
              artworkPath: artworkPaths.artworkPath,
              duration: song.duration,
              isBlacklisted: isSongBlacklisted(song.songId, song.path),
              path: song.path,
              isKnownSource: true
            };
            result.updatedData = data;
          }
          logger.debug(`song data updated successfully`, { songId });
          return result;
          // eslint-disable-next-line @typescript-eslint/no-explicit-any
        } catch (err: any) {
          if ('message' in err) {
            result.reason = err.message;
            sendMessageToRenderer({
              messageCode: 'METADATA_UPDATE_FAILED',
              data: { message: err.message }
            });
          }
          logger.error('Song metadata update failed.', { err });
          return result;
        }
      }
    }
    return result;
  }
  logger.error('Failed to update songsdata. Songs array is empty.', { songs });
  throw new Error('Failed to update songsdata. Songs array is empty.');
};

export default updateSongId3Tags;
