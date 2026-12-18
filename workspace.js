const gallery = document.querySelector(".gallery-plate");
const galleryLink = gallery.querySelector(".gallery-image");
const fullImage = gallery.querySelector(".gallery-full");
const movie = gallery.querySelector("video");
const watchLink = gallery.querySelector(".watch-link");
const watchLabel = watchLink.querySelector("span").textContent;
const viewButtons = document.querySelectorAll("[data-view]");
const viewNote = document.querySelector(".view-note");
let currentView = "overview";
const views = {
  overview: {
    title: "Cluster overview",
    name: "Overview",
    mobile: "overview-phone",
    description:
      "Cluster overview showing Pod readiness, unavailable Deployments, and recent warning events.",
    note: "See which containers are crash-looping and which Deployments have too few available replicas.",
  },
  inspector: {
    title: "Pod inspector",
    name: "Inspector",
    mobile: "inspector-phone",
    description: "The auth-web container has restarted seven times. Its last exit code was 1.",
    note: "Check the container’s last exit code without leaving the Pod list.",
  },
  previous: {
    title: "Previous container logs",
    name: "Logs",
    mobile: "logs-phone",
    description:
      "Previous auth-web log lines show a refused connection and a failed database migration.",
    note: "Read logs from the previous container instance. When you switch Pods, the log session stays with its original Pod and container.",
  },
};
function selectView(id) {
  currentView = id;
  const view = views[id];
  movie.pause();
  movie.hidden = true;
  galleryLink.hidden = false;
  fullImage.hidden = false;
  const img = galleryLink.querySelector("img");
  galleryLink.querySelector("source").srcset = "media/" + view.mobile + ".webp";
  img.src = galleryLink.href = fullImage.href = "media/" + id + ".webp";
  img.alt = view.description;
  galleryLink.dataset.imageTitle = view.title;
  viewNote.textContent = view.note;
  watchLink.querySelector("span").textContent = watchLabel;
  for (const button of viewButtons)
    button.setAttribute("aria-pressed", String(button.dataset.view === id));
}
for (const button of viewButtons) {
  button.addEventListener("click", () => selectView(button.dataset.view));
}

watchLink.addEventListener("click", (event) => {
  if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
  event.preventDefault();
  if (!movie.hidden) {
    selectView(currentView);
    return;
  }
  const cut = matchMedia("(max-width: 650px)").matches ? "phone" : "wide";
  movie.poster = "media/trace-" + cut + ".webp";
  movie.src = "media/trace-" + cut + ".mp4";
  movie.preload = "metadata";
  galleryLink.hidden = true;
  fullImage.hidden = true;
  movie.hidden = false;
  for (const button of viewButtons) button.setAttribute("aria-pressed", "false");
  viewNote.textContent =
    "Why is auth-web crashing? Filter 10,000 synthetic Pods and check the last lines before the container exited.";
  watchLink.querySelector("span").textContent = "Return to " + views[currentView].name;
  movie.focus({ preventScroll: true });
  const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const bounds = movie.getBoundingClientRect();
  if (bounds.top < document.querySelector(".site-head").offsetHeight || bounds.bottom > innerHeight)
    movie.scrollIntoView({ block: "center", behavior: reducedMotion ? "instant" : "smooth" });
  if (!reducedMotion) movie.play().catch(() => {});
});
movie.addEventListener("error", () => {
  selectView(currentView);
  watchLink.hidden = true;
  viewNote.textContent = "The video is unavailable. " + views[currentView].note;
});
const viewer = document.querySelector("#image-viewer");
const imageScroll = viewer.querySelector(".image-scroll");
const enlarged = new Image();
const zoom = viewer.querySelector(".zoom-toggle");
for (const link of document.querySelectorAll(".capture-link, .gallery-full")) {
  link.addEventListener("click", (event) => {
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    const capture = link === fullImage ? galleryLink : link;
    document.querySelector("#image-title").textContent = capture.dataset.imageTitle;
    enlarged.alt = capture.querySelector("img").alt;
    enlarged.src = link.href;
    imageScroll.replaceChildren(enlarged);
    zoom.setAttribute("aria-pressed", "false");
    viewer.classList.remove("actual-size");
    (link === galleryLink ? fullImage : link).focus({ preventScroll: true });
    viewer.showModal();
    imageScroll.scrollTo(0, 0);
  });
}
zoom.addEventListener("click", () => {
  zoom.setAttribute("aria-pressed", String(viewer.classList.toggle("actual-size")));
});
viewer.addEventListener("click", (event) => {
  if (event.target !== viewer) return;
  const r = viewer.getBoundingClientRect();
  if (
    event.clientX < r.left ||
    event.clientX > r.right ||
    event.clientY < r.top ||
    event.clientY > r.bottom
  )
    viewer.close();
});

const sectionLinks = [
  ...document.querySelectorAll('.sections a[href^="#"], .mobile-sections nav a[href^="#"]'),
];
const sectionIds = [...new Set(sectionLinks.map((link) => link.hash))];
let frame = 0;
function markSection() {
  frame = 0;
  const marker = document.querySelector(".site-head").offsetHeight + 48;
  const atEnd = innerHeight + scrollY >= document.documentElement.scrollHeight - 2;
  const active =
    scrollY > 0 && atEnd
      ? sectionIds[sectionIds.length - 1]
      : sectionIds
          .filter((id) => document.querySelector(id).getBoundingClientRect().top <= marker)
          .pop();
  for (const link of sectionLinks) {
    if (link.hash === active) link.setAttribute("aria-current", "location");
    else link.removeAttribute("aria-current");
  }
}
function scheduleSection() {
  if (!frame) frame = requestAnimationFrame(markSection);
}
addEventListener("scroll", scheduleSection, { passive: true });
addEventListener("resize", scheduleSection);
markSection();
