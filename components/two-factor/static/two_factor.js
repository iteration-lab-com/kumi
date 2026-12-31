// The page /account/two-factor: turning the second step on. The secret and the recovery
// codes are each in one answer and nowhere else, so they are shown from the answer, here.
(function () {
  if (window.__kumiTwoFactor) return;
  window.__kumiTwoFactor = true;
  function say(text) {
    var message = document.getElementById("two-factor-message");
    if (!message) return;
    message.hidden = false;
    message.textContent = text;
  }
  function post(path, body) {
    return fetch(path, {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json" },
      body: JSON.stringify(body),
    }).then(function (answer) {
      return answer.json().then(function (data) {
        return { ok: answer.ok, data: data };
      });
    });
  }
  document.addEventListener("click", function (event) {
    var begin = event.target && event.target.closest ? event.target.closest("[data-two-factor-begin]") : null;
    if (!begin || begin.disabled) return;
    var enrol = document.getElementById("two-factor-enrol");
    if (!enrol) return;
    begin.disabled = true;
    post("/account/two-factor/begin", {})
      .then(function (answer) {
        if (!answer.ok) {
          begin.disabled = false;
          say(answer.data.message || "That did not work. Try again in a moment.");
          return;
        }
        document.getElementById("two-factor-secret").textContent = answer.data.secret;
        document.getElementById("two-factor-uri").setAttribute("href", answer.data.uri);
        enrol.hidden = false;
      })
      .catch(function () {
        begin.disabled = false;
        say("The server did not answer. Try again in a moment.");
      });
  });
  document.addEventListener("submit", function (event) {
    var confirm = event.target;
    if (!confirm || confirm.id !== "two-factor-confirm") return;
    var enrol = document.getElementById("two-factor-enrol");
    var codes = document.getElementById("two-factor-codes");
    var begin = document.querySelector("[data-two-factor-begin]");
    var message = document.getElementById("two-factor-message");
    if (!enrol || !codes) return;
    event.preventDefault();
    post("/account/two-factor/confirm", { code: confirm.elements.code.value })
      .then(function (answer) {
        if (!answer.ok) {
          say(answer.data.message || "That did not work. Try again.");
          return;
        }
        var list = codes.querySelector("ul");
        answer.data.codes.forEach(function (code) {
          var item = document.createElement("li");
          item.textContent = code;
          list.appendChild(item);
        });
        enrol.hidden = true;
        if (begin) begin.hidden = true;
        if (message) message.hidden = true;
        codes.hidden = false;
      })
      .catch(function () {
        say("The server did not answer. Try again in a moment.");
      });
  });
})();
