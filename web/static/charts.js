/* Infobulle riche des graphiques : delegation sur [data-tt] (JSON), ligne verticale pointillee, aucune dependance. */
(function () {
  var tip = null;
  var cur = null;
  function mk() {
    tip = document.createElement("div");
    tip.className = "tt";
    tip.setAttribute("role", "tooltip");
    tip.hidden = true;
    document.body.appendChild(tip);
  }
  function div(cls, text) {
    var d = document.createElement("div");
    d.className = cls;
    if (text !== undefined) d.textContent = text;
    return d;
  }
  function build(d) {
    tip.textContent = "";
    if (d.h) tip.appendChild(div("tt-h", d.h));
    if (d.v) {
      var v = div("tt-v");
      var b = document.createElement("b");
      b.textContent = d.v;
      v.appendChild(b);
      tip.appendChild(v);
    }
    (d.s || []).forEach(function (r) {
      var row = div("tt-r");
      var dot = document.createElement("span");
      dot.className = "tt-dot";
      dot.style.background = r.c;
      row.appendChild(dot);
      if (r.n) row.appendChild(div("tt-n", r.n));
      var val = div("tt-val");
      var b2 = document.createElement("b");
      b2.textContent = r.v;
      val.appendChild(b2);
      row.appendChild(val);
      tip.appendChild(row);
    });
    (d.l || []).forEach(function (s) { tip.appendChild(div("tt-l", s)); });
    (d.e || []).forEach(function (e) {
      var row = div("tt-e");
      var dot = document.createElement("span");
      dot.className = "tt-dot k" + (e.k || 0);
      row.appendChild(dot);
      var box = document.createElement("div");
      box.appendChild(div("tt-s", e.s));
      if (e.t) box.appendChild(div("tt-t", e.t));
      row.appendChild(box);
      tip.appendChild(row);
    });
  }
  function line(el, on) {
    var svg = el.closest("svg");
    var ln = svg && svg.querySelector(".tt-line");
    var pt = svg && svg.querySelector(".tt-pt");
    if (pt) {
      var y = el.getAttribute("data-y");
      if (on && y !== null) {
        var px = el.getAttribute("data-x");
        pt.setAttribute("x1", px); pt.setAttribute("x2", px); pt.setAttribute("y1", y); pt.setAttribute("y2", y);
        pt.classList.add("on");
      } else pt.classList.remove("on");
    }
    if (!ln) return;
    if (on) {
      var x = el.getAttribute("data-x");
      if (x === null) return;
      ln.setAttribute("x1", x);
      ln.setAttribute("x2", x);
      ln.classList.add("on");
    } else ln.classList.remove("on");
  }
  function place(ev) {
    var w = tip.offsetWidth, h = tip.offsetHeight;
    var x = ev.clientX + 14, y = ev.clientY + 14;
    if (x + w > window.innerWidth - 6) x = Math.max(6, ev.clientX - w - 14);
    if (y + h > window.innerHeight - 6) y = Math.max(6, ev.clientY - h - 14);
    tip.style.left = x + "px";
    tip.style.top = y + "px";
  }
  function hide() {
    if (cur) line(cur, false);
    cur = null;
    if (tip) tip.hidden = true;
  }
  document.addEventListener("pointermove", function (ev) {
    var el = ev.target.closest ? ev.target.closest("[data-tt]") : null;
    if (!el) return hide();
    if (!tip) mk();
    if (el !== cur) {
      if (cur) line(cur, false);
      var d;
      try { d = JSON.parse(el.getAttribute("data-tt")); } catch (e) { return hide(); }
      build(d);
      cur = el;
      line(el, true);
      tip.hidden = false;
    }
    place(ev);
  });
  document.addEventListener("DOMContentLoaded", function () {
    /* le <title> natif sert de repli sans script : on le retire pour ne pas doubler l'infobulle */
    document.querySelectorAll("[data-tt] > title").forEach(function (t) { t.remove(); });
  });
  document.addEventListener("pointerleave", hide);
  document.addEventListener("scroll", hide, true);
})();
