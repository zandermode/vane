// Phase 1 fixture: the service worker script is loaded but not executed yet.
// A future phase will run this in the isolated ServiceWorker context.
self.addEventListener("install", () => {
  console.log("hello-vantheor service worker installed");
});
