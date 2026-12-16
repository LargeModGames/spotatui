// Runs in the disposable WebView2 profile only. Log timings and sizes, never URLs or tokens.
(() => {
  let socket;
  let liked = 0;
  let table = 0;
  let stage = "home";
  let listAt;
  const mark = (name) => {
    const time = Math.round(performance.now());
    const elements = document.getElementsByTagName("*").length;
    document.title = `bench-${name}-${time}-${elements}-${liked}-${table}`;
  };

  const send = WebSocket.prototype.send;
  WebSocket.prototype.send = function (data) {
    if (socket !== this) {
      socket = this;
      this.addEventListener("message", ({ data }) => {
        if (typeof data !== "string") return;
        if (data.startsWith('{"kind":"liked"')) liked = data.length;
        if (data.startsWith('{"kind":"track_table"')) table = data.length;
      });
    }
    // The Rust fixture supplies the results. Never refresh them from a service.
    if (typeof data === "string" && data.includes('"OpenLibrary":"LikedSongs"'))
      return;
    return send.call(this, data);
  };

  const painted = (check, next) => {
    const verify = () => {
      if (check()) requestAnimationFrame(next);
      else requestAnimationFrame(verify);
    };
    requestAnimationFrame(verify);
  };
  const home = () =>
    document.querySelector(".home .welcome-banner") &&
    document.querySelector(".home article.release") &&
    !document.querySelector('[aria-modal="true"]');
  painted(home, () => {
    mark("home");
    stage = "loaded";
  });
  const timer = setInterval(() => {
    if (stage === "loaded" && liked > 1_000_000) {
      const row = document.querySelector(".liked-tile")?.closest("button");
      if (!row) return;
      stage = "painting";
      mark("loaded");
      row.click();
      painted(
        () =>
          document
            .querySelector(".main-view .track-rows [role=option]")
            ?.textContent.includes("Song 0"),
        () => {
          mark("list");
          listAt = performance.now();
          stage = "list";
        },
      );
    } else if (stage === "list" && performance.now() - listAt > 3500) {
      stage = "returning";
      document.querySelector(".home-button").click();
      painted(
        () => document.querySelector(".home")?.offsetHeight,
        () => {
          mark("back");
          stage = "back";
        },
      );
    } else if (stage === "back" && liked < 100_000) {
      mark("replace");
      stage = "replace";
    } else if (stage === "replace" && liked < 500) {
      mark("release");
      clearInterval(timer);
      setTimeout(() => socket.send(JSON.stringify({ type: "quit" })), 3500);
    }
  }, 100);
})();
