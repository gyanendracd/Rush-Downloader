/* English text of the Editor page (src/Editor.tsx): a part of a video is
 * chosen while it plays, and only that part is downloaded. */
export const editor = {
  title: "Video editor",
  intro: "Cut a clip out of a video. Only the part you choose is downloaded, not the whole video.",
  /** On a video's card on Home: the scissors that open it here. */
  clipThis: "Cut a clip from this video",
  link: {
    label: "Video link",
    placeholder: "Paste a video link to cut a clip from",
    open: "Open",
    notALink: "That is not a link to a video page",
  },
  empty: {
    title: "No video open",
    text: "Paste a video link above, or press the scissors on a video's card on Home.",
  },
  opening: "Opening the video…",
  /** `why`: what the site or the downloader said. */
  failed: (why: string) => `This video could not be opened: ${why}`,
  player: {
    region: "The video, to choose the clip from",
    play: "Play (Space)",
    pause: "Pause (Space)",
    mute: "Mute",
    unmute: "Unmute",
    playClip: "Play clip",
    playClipTitle: "Play the chosen part from its start to its end",
    noPreview:
      "This site's video cannot be played here, so set the clip's start and end by their times. The clip downloads the same way.",
  },
  timeline: {
    start: "Clip start",
    end: "Clip end",
    setStart: "Start here",
    setEnd: "End here",
    setStartTitle: "Start the clip where the video is now (I)",
    setEndTitle: "End the clip where the video is now (O)",
  },
  fields: {
    start: "Start",
    end: "End",
    length: "Clip length",
  },
  quality: "Quality",
  exact: "Cut exactly at these moments",
  exactOn: "The clip is encoded again, which takes a little longer.",
  exactOff: "Quicker, but the clip may start up to a few seconds early, at the video's nearest key frame.",
  download: "Download clip",
  /** Beside the Download button: "0:30.0 clip · 720p". */
  summary: (length: string, quality: string) => `${length} clip · ${quality}`,
  started: "The clip is downloading",
};
