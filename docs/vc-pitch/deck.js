"use strict";

(function initHuntOSDeck() {
  const slides = Array.from(document.querySelectorAll(".slide"));
  const total = slides.length;
  if (total === 0) return;

  const prevBtn = document.getElementById("btn-prev");
  const nextBtn = document.getElementById("btn-next");
  const notesBtn = document.getElementById("btn-notes");
  const printBtn = document.getElementById("btn-print");
  const counterEl = document.getElementById("slide-counter");
  const progressFill = document.getElementById("progress-fill");
  const scrubberEl = document.getElementById("scrubber");
  const notesDrawer = document.getElementById("notes-drawer");
  const notesText = document.getElementById("notes-text");
  const liveAnnouncer = document.getElementById("live-announcer");

  let current = 0;
  let notesOpen = false;
  const scrubButtons = [];

  function clampIndex(idx) {
    if (idx < 0) return 0;
    if (idx >= total) return total - 1;
    return idx;
  }

  function readHashIndex() {
    const match = /^#slide-(\d+)$/.exec(window.location.hash);
    if (!match) return 0;
    return clampIndex(parseInt(match[1], 10) - 1);
  }

  function pad2(n) {
    return n < 10 ? "0" + String(n) : String(n);
  }

  function buildScrubber() {
    if (!scrubberEl) return;
    slides.forEach(function (slide, idx) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "scrub-dot";
      btn.textContent = String(idx + 1);
      const heading = slide.getAttribute("data-title") || "Slide " + String(idx + 1);
      btn.title = String(idx + 1) + ". " + heading;
      btn.setAttribute("aria-label", "Go to slide " + String(idx + 1) + ": " + heading);
      btn.addEventListener("click", function () {
        goTo(idx, true);
      });
      scrubberEl.appendChild(btn);
      scrubButtons.push(btn);
    });
  }

  function render() {
    slides.forEach(function (slide, idx) {
      const active = idx === current;
      slide.classList.toggle("is-active", active);
      slide.setAttribute("aria-hidden", active ? "false" : "true");
    });

    scrubButtons.forEach(function (btn, idx) {
      const active = idx === current;
      btn.classList.toggle("is-active", active);
      btn.setAttribute("aria-current", active ? "step" : "false");
    });

    if (counterEl) {
      counterEl.textContent = pad2(current + 1) + " / " + pad2(total);
    }

    if (progressFill) {
      const pct = ((current + 1) / total) * 100;
      progressFill.style.width = pct.toFixed(2) + "%";
    }

    if (prevBtn) prevBtn.disabled = current === 0;
    if (nextBtn) nextBtn.disabled = current === total - 1;

    const activeSlide = slides[current];
    const note = activeSlide.getAttribute("data-notes") || "No speaker notes for this slide.";
    if (notesText) notesText.textContent = note;

    if (liveAnnouncer) {
      const title = activeSlide.getAttribute("data-title") || "Slide " + String(current + 1);
      liveAnnouncer.textContent = "Slide " + String(current + 1) + " of " + String(total) + ": " + title;
    }
  }

  function goTo(idx, updateHash) {
    current = clampIndex(idx);
    render();
    if (updateHash) {
      const targetHash = "#slide-" + String(current + 1);
      if (window.location.hash !== targetHash) {
        window.history.replaceState(null, "", targetHash);
      }
    }
  }

  function toggleNotes() {
    notesOpen = !notesOpen;
    if (notesDrawer) {
      notesDrawer.classList.toggle("is-hidden", !notesOpen);
    }
    if (notesBtn) {
      notesBtn.classList.toggle("btn-active", notesOpen);
      notesBtn.setAttribute("aria-expanded", notesOpen ? "true" : "false");
    }
  }

  function triggerPrint() {
    window.print();
  }

  if (prevBtn) {
    prevBtn.addEventListener("click", function () {
      goTo(current - 1, true);
    });
  }

  if (nextBtn) {
    nextBtn.addEventListener("click", function () {
      goTo(current + 1, true);
    });
  }

  if (notesBtn) {
    notesBtn.addEventListener("click", toggleNotes);
  }

  if (printBtn) {
    printBtn.addEventListener("click", triggerPrint);
  }

  window.addEventListener("hashchange", function () {
    goTo(readHashIndex(), false);
  });

  document.addEventListener("keydown", function (ev) {
    if (ev.metaKey || ev.ctrlKey || ev.altKey) return;
    const tag = ev.target && ev.target.tagName ? ev.target.tagName.toLowerCase() : "";
    if (tag === "input" || tag === "textarea" || tag === "select") return;

    switch (ev.key) {
      case "ArrowRight":
      case "PageDown":
        ev.preventDefault();
        goTo(current + 1, true);
        break;
      case " ":
        ev.preventDefault();
        goTo(current + (ev.shiftKey ? -1 : 1), true);
        break;
      case "ArrowLeft":
      case "PageUp":
        ev.preventDefault();
        goTo(current - 1, true);
        break;
      case "Home":
        ev.preventDefault();
        goTo(0, true);
        break;
      case "End":
        ev.preventDefault();
        goTo(total - 1, true);
        break;
      case "n":
      case "N":
        ev.preventDefault();
        toggleNotes();
        break;
      case "p":
      case "P":
        ev.preventDefault();
        triggerPrint();
        break;
      default:
        break;
    }
  });

  buildScrubber();
  goTo(readHashIndex(), false);
})();
