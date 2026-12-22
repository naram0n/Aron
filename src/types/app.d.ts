import NodeID3 from 'node-id3';
import { ReactElement, ReactNode } from 'react';
import { ButtonProps } from '../renderer/src/components/Button';
import { api } from '../preload';

declare global {
  interface Window {
    electron: ElectronAPI;
    api: typeof api;
  }

  type LogMessageTypes = 'INFO' | 'WARN' | 'ERROR';

  type IpcChannels =
    | 'app/beforeQuitEvent'
    | 'app/Close'
    | 'app/minimize'
    | 'app/toggleMaximize'
    | 'app/focused'
    | 'app/blurred'
    | 'app/systemThemeChange'
    | 'app/getSongPosition'
    | 'app/incrementNoOfSongListens'
    | 'app/addMusicFolder'
    | 'app/getSong'
    | 'app/getAllSongs'
    | 'app/saveUserData'
    | 'app/getUserData'
    | 'app/search'
    | 'app/getSongInfo'
    | 'app/openDevTools'
    | 'app/getArtistArtworks'
    | 'app/getArtistData'
    | 'app/getAlbumData'
    | 'app/getPlaylistData'
    | 'app/addNewPlaylist'
    | 'app/removePlaylists'
    | 'app/addSongToPlaylist'
    | 'app/removeSongsFromLibrary'
    | 'app/deleteSongFromSystem'
    | 'app/resyncSongsLibrary'
    | 'app/restoreBlacklistedSong'
    | 'app/updateSongId3Tags'
    | 'app/getSongId3Tags'
    | 'app/openLogFile'
    | 'revealSongInFileExplorer'
    | 'app/openInBrowser'
    | 'app/removeAMusicFolder'
    | 'app/sendMessageToRendererEvent'
    | 'app/dataUpdateEvent'
    | 'app/toggleMiniPlayer'
    | 'app/toggleAutoLaunch'
    | 'app/getFolderData'
    | 'app/restartRenderer'
    | 'app/restartApp'
    | 'app/resetApp'
    | 'app/player/songPlaybackStateChange'
    | 'app/player/toggleSongPlaybackState'
    | 'app/player/skipForward'
    | 'app/player/skipBackward'
    | 'app/player/toggleSongPlaybackState'
    | 'app/player/skipBackward';

  interface ImageCoverData {
    format: string;
    data: Buffer;
  }

  // ? Song data related types

  interface SavableSongData {
    songId: string;
    title: string;
    duration: number;
    artists?: { artistId: string; name: string }[];
    album?: { albumId: string; name: string };
    albumArtists?: { artistId: string; name: string }[];
    bitrate?: number;
    trackNo?: number;
    discNo?: number;
    noOfChannels?: number;
    year?: number;
    sampleRate?: number;
    isArtworkAvailable: boolean;
    path: string;
    createdDate?: number;
    modifiedDate?: number;
    addedDate: number;
  }

  interface ArtworkPaths {
    isDefaultArtwork: boolean;
    artworkPath: string;
    optimizedArtworkPath: string;
  }

  interface SongData extends SavableSongData {
    artworkPaths: ArtworkPaths;
    isBlacklisted: boolean;
  }

  interface AudioPlayerData {
    songId: string;
    title: string;
    artists?: {
      artistId: string;
      name: string;
      artworkPath?: string;
      onlineArtworkPaths?: OnlineArtistArtworks;
    }[];
    duration: number;
    artwork?: string | Buffer | Uint8Array;
    artworkPath?: string;
    path: string;
    album?: { albumId: string; name: string };
    isKnownSource: boolean;
    isBlacklisted: boolean;
  }

  interface AudioInfo {
    title: string;
    artists?: { artistId: string; name: string }[];
    album?: { albumId: string; name: string };
    duration: number;
    artworkPaths: ArtworkPaths;
    path: string;
    songId: string;
    addedDate: number;
    year?: number;
    isBlacklisted: boolean;
    trackNo?: number;
  }

  type PaginatingData = { start: number; end: number };

  interface PaginatedResult<DataType, SortType extends string> {
    data: DataType[];
    sortType: SortType;
    start: number;
    end: number;
    total: number;
  }

  // ? Song listening data related types

  interface SongListeningData {
    /** song id of the relevant song */
    songId: string;
    /** no of song skips.
     * Incremented if the song is skipped less than 5 seconds */
    skips?: number;
    /** no of full listens.
     * Incremented if the user has listened to more than 80% of the song. */
    fullListens?: number;
    /** no of playlists the song was added.
     * Incremented if the user added the song to any playlist. */
    inNoOfPlaylists?: number;
    /** an array of listening records for each year. */
    listens: YearlyListeningRate[];
    /** an array of listening records for each year. */
    seeks?: SongSeek[];
  }

  interface SongSeek {
    position: number;
    seeks: number;
  }
  interface YearlyListeningRate {
    year: number;
    /** [Date in milliseconds, No of listens in that day] [] */
    listens: [number, number][];
  }

  interface ListeningDataTypes extends Omit<SongListeningData, 'listens'> {
    listens: number;
  }

  // ? Audio player related types

  type RepeatTypes = 'false' | 'repeat' | 'repeat-1';

  type PlayerTypes = 'normal' | 'mini' | 'full';

  type PlayerVolume = { isMuted: boolean; value: number };
  interface Player {
    isCurrentSongPlaying: boolean;
    volume: PlayerVolume;
    isRepeating: RepeatTypes;
    songPosition: number;
    isShuffling: boolean;
    isPlayerStalled: boolean;
    playbackRate: number;
  }

  type SongSkipReason = 'USER_SKIP' | 'PLAYER_SKIP';

  // ? Song queue related types

  interface Queue {
    currentSongIndex: number | null;
    queue: string[];
    queueBeforeShuffle?: number[];
    queueId?: string;
    queueType: QueueTypes;
  }

  interface QueuedSong {
    title: string;
    artists: string[];
    path: string;
    artworkPath: string;
    duration: number;
    songId: string;
  }

  type QueueTypes = 'album' | 'playlist' | 'artist' | 'songs' | 'folder';

  // ? User data related types

  type AppThemeWithoutSystem = 'dark' | 'light';

  type AppTheme = AppThemeWithoutSystem | 'system';

  type UserDataTypes =
    | 'theme'
    | 'currentSong.songId'
    | 'currentSong.stoppedPosition'
    | 'volume.value'
    | 'volume.isMuted'
    | 'musicFolders'
    | 'defaultPage'
    | 'queue'
    | 'isShuffling'
    | 'isRepeating'
    | 'windowPositions.mainWindow'
    | 'windowPositions.miniPlayer'
    | 'windowDiamensions.mainWindow'
    | 'windowDiamensions.miniPlayer'
    | 'windowState'
    | 'recentSearches'
    | 'preferences.isMiniPlayerAlwaysOnTop'
    | 'preferences.autoLaunchApp'
    | 'preferences.hideWindowOnClose'
    | 'preferences.openWindowAsHiddenOnSystemStart'
    | 'preferences.saveVerboseLogs'
    | 'storageMetrics'
    | PageSortTypes;

  type AppUpdatesState =
    | 'UNKNOWN'
    | 'CHECKING'
    | 'LATEST'
    | 'OLD'
    | 'ERROR'
    | 'NO_NETWORK_CONNECTION';

  interface Blacklist {
    songBlacklist: string[];
    folderBlacklist: string[];
  }

  interface UserData {
    theme: AppThemeData;
    musicFolders: FolderStructure[];
    preferences: {
      autoLaunchApp: boolean;
      openWindowMaximizedOnStart: boolean;
      openWindowAsHiddenOnSystemStart: boolean;
      isMiniPlayerAlwaysOnTop: boolean;
      hideWindowOnClose: boolean;
      saveVerboseLogs: boolean;
    };
    windowPositions: {
      mainWindow?: WindowCordinates;
      miniPlayer?: WindowCordinates;
    };
    windowDiamensions: {
      mainWindow?: WindowCordinates;
      miniPlayer?: WindowCordinates;
    };
    windowState: WindowState;
    recentSearches: string[];
    storageMetrics?: StorageMetrics;
  }

  interface AppThemeData {
    isDarkMode: boolean;
    useSystemTheme: boolean;
  }

  interface WindowCordinates {
    x: number;
    y: number;
  }

  type WindowState = 'maximized' | 'normal' | 'minimized';
  interface MusicFolderData {
    path: string;
    stats: {
      lastModifiedDate: Date;
      lastChangedDate: Date;
      fileCreatedDate: Date;
      lastParsedDate: Date;
    };
  }

  interface FolderStructure extends MusicFolderData {
    subFolders: FolderStructure[];
    noOfSongs?: number;
  }

  interface MusicFolder extends FolderStructure {
    songIds: string[];
    isBlacklisted: boolean;
    subFolders: MusicFolder[];
  }

  // ? LocalStorage related types

  interface Preferences {
    seekbarScrollInterval: number;
    doNotShowBlacklistSongConfirm: boolean;
    isReducedMotion: boolean;
    doNotVerifyWhenOpeningLinks: boolean;
    showSongRemainingTime: boolean;
    showArtistArtworkNearSongControls: boolean;
    disableBackgroundArtworks: boolean;
    noUpdateNotificationForNewUpdate: string;
    defaultPageOnStartUp: DefaultPages;
    enableArtworkFromSongCovers: boolean;
    shuffleArtworkFromSongCovers: boolean;
    removeAnimationsOnBatteryPower: boolean;
    isPredictiveSearchEnabled: boolean;
    showTrackNumberAsSongIndex: boolean;
    allowToPreventScreenSleeping: boolean;
  }

  interface CurrentSong {
    songId: string | null;
    stoppedPosition: number;
    playlistId?: string;
  }

  interface Volume {
    isMuted: boolean;
    value: number;
  }

  interface Playback {
    isShuffling: boolean;
    isRepeating: RepeatTypes;
    currentSong: CurrentSong;
    volume: Volume;
    playbackRate: number;
  }

  interface IgnoredDuplicates {
    artists: string[];
    albums: string[];
  }

  interface SortingStates {
    songsPage?: SongSortTypes;
    artistsPage?: ArtistSortTypes;
    playlistsPage?: PlaylistSortTypes;
    albumsPage?: AlbumSortTypes;
    musicFoldersPage?: FolderSortTypes;
  }

  interface LocalStorage {
    preferences: Preferences;
    playback: Playback;
    queue: Queue;
    ignoredSeparateArtists: string[];
    ignoredSongsWithFeatArtists: string[];
    ignoredDuplicates: IgnoredDuplicates;
    sortingStates: SortingStates;
  }

  // ? Playlists related types

  interface SavablePlaylist {
    playlistId: string;
    name: string;
    /** song ids of the songs in the playlist */
    songs: string[];
    createdDate: Date;
    isArtworkAvailable: boolean;
  }

  interface Playlist extends SavablePlaylist {
    artworkPaths: ArtworkPaths;
  }

  // ? Albums related types

  interface SavableAlbum {
    albumId: string;
    title: string;
    artists?: {
      name: string;
      artistId: string;
    }[];
    songs: {
      title: string;
      songId: string;
    }[];
    year?: number;
    artworkName?: string;
  }

  interface Album extends SavableAlbum {
    artworkPaths: ArtworkPaths;
  }

  // ? Artists related types

  interface SavableArtist {
    artistId: string;
    songs: {
      title: string;
      songId: string;
    }[];
    albums?: {
      title: string;
      albumId: string;
    }[];
    name: string;
    artworkName?: string;
    onlineArtworkPaths?: OnlineArtistArtworks;
  }

  interface Artist extends SavableArtist {
    artworkPaths: ArtworkPaths;
  }

  interface ArtistInfoFromNet {
    artistArtworks?: OnlineArtistArtworks;
  }

  interface OnlineArtistArtworks {
    picture_small: string;
    picture_medium: string;
    picture_xl?: string;
  }

  //  ? Storage related types

  interface AppDataStorageMetrics {
    appDataSize: number;
    artworkCacheSize: number;
    tempArtworkCacheSize: number;
    totalArtworkCacheSize: number;
    logSize: number;
    songDataSize: number;
    artistDataSize: number;
    albumDataSize: number;
    playlistDataSize: number;
    userDataSize: number;
    librarySize: number;
    totalKnownItemsSize: number;
    otherSize: number;
  }

  interface StorageMetrics {
    rootSizes: { freeSpace: number; size: number };
    remainingSize: number;
    appFolderSize: number;
    appDataSizes: AppDataStorageMetrics;
    totalSize: number;
    generatedDate: string;
  }

  // ? Search related types

  type SearchFilters = 'All' | 'Artists' | 'Albums' | 'Songs' | 'Playlists';

  interface SearchResult {
    songs: SongData[];
    artists: Artist[];
    albums: Album[];
    playlists: Playlist[];
    availableResults: string[];
  }

  // ? Prompt menu related types

  interface PromptMenuData {
    prompt: ReactNode;
    className?: string;
    isOneTime?: boolean;
  }
  interface PromptMenuNavigationHistoryData {
    isVisible: boolean;
    prompts: PromptMenuData[];
    currentActiveIndex: number;
  }

  // ? Notification panel related

  type DefaultCodes = 'SUCCESS' | 'FAILURE' | 'LOADING' | 'INFO';

  type ErrorCodes =
    | 'SONG_NOT_FOUND'
    | 'ARTISTS_NOT_FOUND'
    | 'EMPTY_SONG_ARRAY'
    | 'EMPTY_USERDATA'
    | 'DATA_FILE_ERROR'
    | 'EMPTY_BLACKLIST'
    | 'SONG_DATA_SEND_FAILED'
    | 'NO_BLACKLISTED_SONG_IN_GIVEN_PATH'
    | 'CREATE_TEMP_ARTWORK_FAILED'
    | 'READING_MODIFICATIONS_FAILED'
    | 'FOLDER_MODIFICATIONS_CHECK_FAILED'
    | 'SONG_EXT_NOT_SUPPORTED_FOR_METADATA_UPDATES'
    | 'RESET_FAILED'
    | 'MUSIC_FOLDER_DELETED'
    | 'EMPTY_MUSIC_FOLDER_DELETED'
    | 'OPEN_SONG_IN_EXPLORER_FAILED'
    | 'METADATA_UPDATE_FAILED'
    | 'DESTINATION_NOT_SELECTED'
    | 'ARTWORK_SAVE_FAILED'
    | 'APPDATA_EXPORT_FAILED'
    | 'PLAYLIST_EXPORT_FAILED'
    | 'APPDATA_IMPORT_FAILED'
    | 'APPDATA_IMPORT_FAILED_DUE_TO_MISSING_FILES'
    | 'PLAYLIST_IMPORT_FAILED'
    | 'PLAYLIST_IMPORT_FAILED_DUE_TO_SONGS_OUTSIDE_LIBRARY'
    | 'PLAYLIST_IMPORT_TO_EXISTING_PLAYLIST_FAILED'
    | 'PLAYLIST_CREATION_FAILED'
    | 'PLAYLIST_IMPORT_FAILED_DUE_TO_INVALID_FILE_DATA'
    | 'PLAYLIST_IMPORT_FAILED_DUE_TO_INVALID_FILE_EXTENSION'
    | 'PLAYLIST_NOT_FOUND'
    | 'SONG_REPARSE_FAILED'
    | 'WHITELISTING_FOLDER_FAILED_DUE_TO_BLACKLISTED_PARENT_FOLDER'
    | 'WHITELISTING_SONG_FAILED_DUE_TO_BLACKLISTED_DIRECTORY'
    | 'UNSUPPORTED_FILE_EXTENSION';

  type MessageCodes =
    | DefaultCodes
    | ErrorCodes
    | 'PROMPT_CLOSED_BEFORE_INPUT'
    | 'PARSE_FAILED'
    | 'PARSE_SUCCESSFUL'
    | 'SONG_DELETED'
    | 'NO_NETWORK_CONNECTION'
    | 'NETWORK_DISCONNECTED'
    | 'NETWORK_CONNECTED'
    | 'APP_THEME_CHANGE'
    | 'PLAYBACK_FROM_UNKNOWN_SOURCE'
    | 'AUDIO_PARSING_PROCESS_UPDATE'
    | 'SONG_REMOVE_PROCESS_UPDATE'
    | 'SONG_BLACKLISTED'
    | 'SONG_WHITELISTED'
    | 'FOLDER_BLACKLISTED'
    | 'FOLDER_WHITELISTED'
    | 'PENDING_METADATA_UPDATES_SAVED'
    | 'FOLDER_PARSED_FOR_DIRECTORIES'
    | 'RESET_SUCCESSFUL'
    | 'APPDATA_EXPORT_STARTED'
    | 'APPDATA_IMPORT_STARTED'
    | 'APPDATA_EXPORT_SUCCESS'
    | 'APPDATA_IMPORT_SUCCESS'
    | 'APPDATA_IMPORT_SUCCESS_WITH_PENDING_RESTART'
    | 'PLAYLIST_EXPORT_SUCCESS'
    | 'PLAYLIST_IMPORT_SUCCESS'
    | 'PLAYLIST_RENAME_SUCCESS'
    | 'PLAYLIST_IMPORT_TO_EXISTING_PLAYLIST'
    | 'SONG_REPARSE_SUCCESS'
    | 'ADDED_SONGS_TO_PLAYLIST'
    | 'ARTWORK_SAVED'
    | 'RESYNC_SUCCESSFUL';

  interface MessageToRendererData extends Record<string, unknown> {
    total?: number;
    value?: number;
  }

  type MessageToRendererProps = {
    messageCode: MessageCodes;
    data?: MessageToRendererData;
  };

  interface NotificationPanelData {
    notifications: AppNotification[];
    // notificationsMap: Map<string, AppNotification>;
  }

  type NotificationTypes = 'DEFAULT' | 'WITH_PROGRESS_BAR';

  interface AppNotification {
    duration?: number;
    id: string;
    order?: number;
    content: ReactNode;
    icon?: ReactElement;
    iconName?: string;
    iconClassName?: string;
    buttons?: ButtonProps[];
    type?: NotificationTypes;
    progressBarData?: {
      total: number;
      value: number;
    };
  }

  // ? Navigation History related data

  interface NavigationHistory {
    pageTitle: PageTitles;
    data?: PageData;
    onPageChange?: (changedPageTitle: PageTitles, changedPageData?: PageData) => void;
  }

  interface PageData<R = unknown> extends Record<string, R> {
    scrollTopOffset?: number;
    isLowResponseRequired?: boolean;
    preventScreenSleeping?: boolean;
  }

  interface NavigationHistoryData {
    pageHistoryIndex: number;
    history: NavigationHistory[];
  }

  // ? Navigation History related data

  interface MultipleSelectionData {
    isEnabled: boolean;
    multipleSelections: string[];
    selectionType?: QueueTypes;
  }

  // ? Context menu related related types

  interface ContextMenuAdditionalData {
    title: string;
    artworkPath: string;
    artworkClassName?: string;
    subTitle?: string;
    subTitle2?: string;
    button?: ReactElement;
  }

  interface ContextMenuData {
    isVisible: boolean;
    data?: ContextMenuAdditionalData;
    menuItems: ContextMenuItem[];
    pageX: number;
    pageY: number;
  }

  interface ContextMenuItem {
    label: string;
    class?: string;
    iconName?: string;
    iconClassName?: string;
    isContextMenuItemSeperator?: boolean;
    innerContextMenus?: ContextMenuItem[];
    handlerFunction: null | (() => void);
    isDisabled?: boolean;
  }

  // ? Data sorting related types

  type PageSortTypes =
    | 'sortingStates.songsPage'
    | 'sortingStates.artistsPage'
    | 'sortingStates.playlistsPage'
    | 'sortingStates.albumsPage';

  type SongFilterTypes = 'notSelected' | 'blacklistedSongs' | 'whitelistedSongs';

  type SongSortTypes =
    | 'aToZ'
    | 'zToA'
    | 'addedOrder'
    | 'dateAddedAscending'
    | 'dateAddedDescending'
    | 'releasedYearAscending'
    | 'releasedYearDescending'
    | 'trackNoAscending'
    | 'trackNoDescending'
    | 'artistNameAscending'
    | 'artistNameDescending'
    | 'allTimeMostListened'
    | 'allTimeLeastListened'
    | 'monthlyMostListened'
    | 'monthlyLeastListened'
    | 'artistNameDescending'
    | 'albumNameAscending'
    | 'albumNameDescending'
    | 'blacklistedSongs'
    | 'whitelistedSongs';

  type ArtistSortTypes = 'aToZ' | 'zToA' | 'noOfSongsAscending' | 'noOfSongsDescending';

  type PlaylistSortTypes = 'aToZ' | 'zToA' | 'noOfSongsAscending' | 'noOfSongsDescending';

  type AlbumSortTypes = 'aToZ' | 'zToA' | 'noOfSongsAscending' | 'noOfSongsDescending';

  type FolderSortTypes =
    | 'aToZ'
    | 'zToA'
    | 'noOfSongsAscending'
    | 'noOfSongsDescending'
    | 'blacklistedFolders'
    | 'whitelistedFolders';

  // ? App pages related types

  type DefaultPages = 'Songs' | 'Artists' | 'Albums' | 'Playlists' | 'Folders' | 'Search';

  type PageTitles =
    | DefaultPages
    | 'Settings'
    | 'SongInfo'
    | 'ArtistInfo'
    | 'AlbumInfo'
    | 'PlaylistInfo'
    | 'MusicFolderInfo'
    | 'CurrentQueue'
    | 'SongTagsEditor'
    | 'AllSearchResults';

  type PromiseFunctionReturn = Promise<{ success: boolean; message?: string }>;

  // ? Data updated event related types

  type DataUpdateEventTypes =
    | 'songs'
    | 'songs/newSong'
    | 'songs/updatedSong'
    | 'songs/deletedSong'
    | 'songs/artworks'
    | 'songs/listeningData'
    | 'songs/listeningData/fullSongListens'
    | 'songs/listeningData/skips'
    | 'songs/listeningData/listens'
    | 'songs/listeningData/inNoOfPlaylists'
    | 'artists'
    | 'artists/newArtist'
    | 'artists/updatedArtist'
    | 'artists/deletedArtist'
    | 'artists/artworks'
    | 'albums'
    | 'albums/newAlbum'
    | 'albums/updatedAlbum'
    | 'albums/deletedAlbum'
    | 'playlists'
    | 'playlists/newPlaylist'
    | 'playlists/updatedPlaylist'
    | 'playlists/deletedPlaylist'
    | 'playlists/newSong'
    | 'playlists/deletedSong'
    | 'userData'
    | 'userData/theme'
    | 'userData/currentSong'
    | 'userData/volume'
    | 'userData/queue'
    | 'userData/musicFolder'
    | 'userData/windowPosition'
    | 'userData/windowDiamension'
    | 'userData/recentSearches'
    | 'userData/sortingStates'
    | 'settings/preferences'
    | 'blacklist'
    | 'blacklist/songBlacklist'
    | 'blacklist/folderBlacklist';

  interface DataUpdateEvent {
    dataType: DataUpdateEventTypes;
    eventData: { data?: string[]; message?: string }[];
  }

  interface DetailAvailableEvent<DetailType> extends Event {
    detail: DetailType;
  }

  // ? Logs related types

  interface ErrorLogData {
    os: {
      architecture: string;
      cpu: string;
      platform: NodeJS.Platform;
      os: string;
      totalMemory: number;
    };
    logs: ErrorLog[];
  }

  interface ErrorLog {
    time: string;
    error: {
      name: string;
      message: string;
      stack?: string;
    };
  }

  interface LogsData {
    logs: string[];
  }

  // ? SongTags related types
  type SongTagsAlbumData = {
    title: string;
    albumId?: string;
    noOfSongs?: number;
    artists?: string[];
    artworkPath?: string;
  };

  type SongTagsArtistData = {
    artistId?: string;
    name: string;
    artworkPath?: string;
    onlineArtworkPaths?: OnlineArtistArtworks;
  };

  interface SongTags {
    title: string;
    artists?: SongTagsArtistData[];
    albumArtists?: SongTagsArtistData[];
    album?: SongTagsAlbumData;
    trackNumber?: number;
    releasedYear?: number;
    composer?: string;
    artworkPath?: string;
    duration: number;
    isMetadataSavePending?: boolean;
  }

  interface SongOutsideLibraryData {
    title: string;
    songId: string;
    duration: number;
    path: string;
    artworkPath?: string;
  }

  interface NodeID3Tags extends NodeID3.Tags {
    image: string;
  }

  // ? Release notes related types

  export interface Changelog {
    latestVersion: LatestAppVersion;
    versions: AppVersion[];
  }

  export interface LatestAppVersion {
    version: string;
    phase: string;
    releaseDate: string;
    artwork?: string;
    importantNotes?: string[];
  }

  export interface AppVersion {
    version: string;
    releaseDate: string;
    importantNotes?: string[];
    artwork?: string;
    notes: ChangelogNoteTypes;
  }

  export interface ChangelogNoteTypes {
    new: ChangelogNote[];
    fixed: ChangelogNote[];
    knownIssues: ChangelogNote[];
    developerUpdates: ChangelogNote[];
  }

  export interface ChangelogNote {
    note: string;
  }

  interface UpdateSongDataResult {
    success: boolean;
    reason?: string;
    updatedData?: AudioPlayerData;
  }

  // ? Song metadata results related types

  export type SongMetadataSource = 'GENIUS' | 'DEEZER' | 'ITUNES';

  interface SongMetadataResultFromInternet {
    title: string;
    artists: string[];
    album?: string;
    duration?: number;
    artworkPaths: string[];
    releasedYear?: number;
    language?: string;
    source: SongMetadataSource;
    sourceId: string;
  }

  type ArtAssetKeys = 'nora_logo' | 'song_artwork' | 'album_artwork' | 'playlist_artwork';
}
