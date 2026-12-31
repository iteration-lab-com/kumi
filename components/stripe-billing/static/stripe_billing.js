// The buttons on /billing. Each asks this app for an address at Stripe (a Checkout, or the
// billing portal) and sends the browser there. An action cannot redirect a form post to
// another site, so the address comes back as JSON and the browser is sent on from here.
(function () {
  if (window.__kumiStripeBilling) return;
  window.__kumiStripeBilling = true;
  function say(text) {
    var message = document.getElementById("billing-message");
    if (!message) return;
    message.hidden = false;
    message.textContent = text;
  }
  document.addEventListener("click", function (event) {
    var button = event.target && event.target.closest ? event.target.closest("[data-billing-post]") : null;
    if (!button || button.disabled) return;
    // One id for one checkout: made at the first press and sent again with every further
    // press until an answer came, so that a press repeated after a lost answer is the same
    // request to Stripe and not a second checkout.
    button.disabled = true;
    var body = {};
    if (button.hasAttribute("data-billing-attempt")) {
      if (!button.__kumiAttempt) {
        var bytes = new Uint8Array(16);
        window.crypto.getRandomValues(bytes);
        button.__kumiAttempt = Array.prototype.map
          .call(bytes, function (b) {
            return ("0" + b.toString(16)).slice(-2);
          })
          .join("");
      }
      body.attempt = button.__kumiAttempt;
    }
    fetch(button.getAttribute("data-billing-post"), {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json" },
      body: JSON.stringify(body),
    })
      .then(function (answer) {
        return answer.json().then(function (data) {
          return { ok: answer.ok, data: data };
        });
      })
      .then(function (answer) {
        if (answer.ok && typeof answer.data.url === "string" && answer.data.url.indexOf("https://") === 0) {
          window.location.assign(answer.data.url);
          return;
        }
        button.disabled = false;
        say(answer.data.message || "That did not work. Try again in a moment.");
      })
      .catch(function () {
        button.disabled = false;
        say("The server did not answer. Try again in a moment.");
      });
  });
})();
