import calculateTime from '../utils/calculateTime';

class ListeningDataSession {
  songId: string;
  duration: number;
  abortController: AbortController;
  isPaused: boolean;
  chosenByUser: boolean;
  passedSkipRange: boolean;
  passedFullListenRange: boolean;
  isKnownSource: boolean;
  seconds: number;
  skipEndRange: ReturnType<typeof calculateTime>;
  listenEndRange: ReturnType<typeof calculateTime>;
  intervalId?: NodeJS.Timeout;
  seeks: { position: number; seeks: number }[];

  constructor(songId: string, duration: number, chosenByUser = false, isKnownSource = true) {
    this.songId = songId;
    this.duration = duration;
    this.isKnownSource = isKnownSource;

    this.skipEndRange = calculateTime((duration * 10) / 100);
    this.listenEndRange = calculateTime((duration * 90) / 100);
    this.abortController = new AbortController();
    this.isPaused = true;
    this.chosenByUser = chosenByUser;
    this.passedSkipRange = false;
    this.passedFullListenRange = false;
    this.seconds = 0;
    this.seeks = [];
  }

  recordListeningData() {
    console.warn(
      `Started recording listening data for '${this.songId}'`,
      'duration',
      calculateTime(this.duration)
    );

    console.warn(
      this.songId,
      '-',
      'skip end range:',
      `${this.skipEndRange.minutes}:${this.skipEndRange.seconds}`,
      'full listen range:',
      `${this.listenEndRange.minutes}:${this.listenEndRange.seconds}`
    );

    this.intervalId = setInterval(() => {
      const skipRange = (this.duration * 10) / 100;
      const fullListenRange = (this.duration * 90) / 100;

      //  listen for song skips
      if (!this.passedSkipRange && this.seconds > skipRange) {
        this.passedSkipRange = true;
        console.warn(`User didn't skip ${this.songId} before 10% completion.`);
      }
      // listen for full song listens
      if (!this.passedFullListenRange && this.seconds > fullListenRange) {
        this.passedFullListenRange = true;
        console.warn(`User listened to 90% of ${this.songId}`);
        if (this.isKnownSource)
          window.api.audioLibraryControls.updateSongListeningData(this.songId, 'fullListens', 1);
      }
      if (!this.isPaused) {
        this.seconds += 1;
      }
    }, 1000);
  }

  stopRecording(isSongEnded = false) {
    try {
      if (!isSongEnded && !this.passedFullListenRange)
        console.warn(`User skipped ${this.songId} before 90% completion.`);
      if (!this.passedSkipRange) {
        console.warn(`User skipped ${this.songId}. before 10% completion.`);
        if (this.isKnownSource)
          window.api.audioLibraryControls.updateSongListeningData(this.songId, 'skips', 1);
      }

      const seeks = this.seeks.filter((seekInstance) => seekInstance.seeks >= 3);
      if (seeks.length > 0 && this.isKnownSource) {
        window.api.audioLibraryControls.updateSongListeningData(this.songId, 'seeks', seeks);
      }

      this.abortController.abort();
      clearInterval(this.intervalId);
      console.warn(`Stopping listening data recording of ${this.songId}`);
    } catch (error) {
      console.error(error);
    }
  }

  set addSeekPosition(seekPosition: number) {
    const seekRange = 5;
    for (const seek of this.seeks) {
      const isSeekPositionInRange =
        seekPosition > seek.position - seekRange && seekPosition < seek.position + seekRange;
      if (isSeekPositionInRange) {
        seek.seeks += 1;
        return;
      }
    }
    this.seeks.push({ position: seekPosition, seeks: 1 });
  }
}

export default ListeningDataSession;
