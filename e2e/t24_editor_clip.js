// The Editor: a real video's link is pasted on Home, the scissors on its
// card open it in the Editor, where it is played without being downloaded,
// moved along, and ten seconds of it are downloaded as a clip. It tells how
// long the opening, the first picture and the clip took.
// Needs the internet, yt-dlp and FFmpeg. window.__clipLink picks another
// video (one longer than six minutes).
const link = window.__clipLink ?? "https://www.youtube.com/watch?v=aircAruvnKk";
const out = {};
await waitFor(() => $(".nav-item"), 60000, "the app to load");
click(byText(".nav-item", "Home"));
type(await waitFor(() => $(".paste input"), 5000, "the Home box"), link);
const scissors = await waitFor(() => $(".video-head .icon-btn"), 60000, "the video's card on Home");
// Home has looked the video up: the Editor does not look it up again.
const pressed = performance.now();
click(scissors);
await waitFor(() => $(".editor-stage video") || $(".editor .note-error") || $(".editor-note"), 60000, "the video to open");
out.openedInMs = Math.round(performance.now() - pressed);
out.link = $(".editor-open input")?.value === link;
out.error = $(".editor .note-error")?.textContent ?? null;
out.noPreview = $(".editor-note")?.textContent ?? null;
out.name = $(".editor-name")?.textContent;
const video = $(".editor-stage video");
if (!video) return out;
out.src = video.src.replace(/[0-9a-f]{32}/, "<stream>");
out.soundApart = !!$(".editor-stage audio");

// It plays: the player's place moves on.
await waitFor(() => video.readyState >= 1 || video.error, 30000, "the player to read the video's start");
out.duration = Math.round(video.duration);
click($(".editor-controls .icon-btn"));
await waitFor(() => video.currentTime > 0.2 || video.error, 30000, "the first picture");
out.playingInMs = Math.round(performance.now() - pressed);
await waitFor(() => video.currentTime > 1.5 || video.error, 30000, "the video to play");
out.played = { to: +video.currentTime.toFixed(1), size: `${video.videoWidth}x${video.videoHeight}`, error: video.error?.message ?? null };

// Moved five minutes in, it goes on playing from there.
video.currentTime = 300;
await waitFor(() => video.currentTime > 301.5 || video.error, 40000, "the video to play from the middle");
out.movedTo = +video.currentTime.toFixed(1);
click(byText(".editor-controls .btn", "Start here"));
await sleep(200);
click($(".editor-controls .icon-btn"));
// The clip starts where the player was, and its end moved along with it.
out.startHere = $$(".editor-time input").map((i) => i.value);

// Ten seconds from there, at the smallest size.
const end = $$(".editor-time input")[1];
type(end, String(Math.floor(video.currentTime) + 10));
end.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
await sleep(200);
out.part = { fields: $$(".editor-time input").map((i) => i.value), length: $(".editor-length strong").textContent };
click($$(".editor-output .video-choice").at(-2));
await sleep(200);
out.summary = $(".editor-summary").textContent;
const before = (await invoke("list_downloads")).map((d) => d.id);
const asked = performance.now();
click(byText(".editor-go .btn", "Download clip"));
await waitFor(() => $(".page-head h1")?.textContent === "Downloads", 8000, "the Downloads page");
let clip;
for (let i = 0; i < 360 && !["completed", "failed"].includes(clip?.status); i++) {
  await sleep(500);
  clip = (await invoke("list_downloads")).find((d) => !before.includes(d.id));
}
out.clip = clip && { filename: clip.filename, status: clip.status, error: clip.error, bytes: clip.total, clip: clip.clip, savedInMs: Math.round(performance.now() - asked) };
type($(".paste input") ?? document.createElement("input"), "");
out.errors = errors();
return out;
