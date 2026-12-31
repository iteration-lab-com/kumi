// Signing in with an outside account, both ends of it.
//
// The buttons (partials/oauth_buttons.html): each makes a random value that stays in this
// browser's session storage, asks this app where to send the browser, and sends it there.
// The page a provider sends the browser back to (oauth/callback): takes the code and the
// state from the address, adds the value from session storage, and finishes with a POST.
// The value is what ties the end to the beginning: a sign-in can only be finished in the
// browser, and the tab, that began it.
(function () {
  if (window.__kumiOauthSignin) return;
  window.__kumiOauthSignin = true;
  var KEY = "oauth_browser";
  function messageEl() {
    return document.getElementById("oauth-message");
  }
  function say(text) {
    var message = messageEl();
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
    var button = event.target && event.target.closest ? event.target.closest("[data-oauth-provider]") : null;
    if (!button || button.disabled) return;
    var bytes = new Uint8Array(16);
    window.crypto.getRandomValues(bytes);
    var browser = Array.prototype.map
      .call(bytes, function (b) {
        return ("0" + b.toString(16)).slice(-2);
      })
      .join("");
    window.sessionStorage.setItem(KEY, browser);
    button.disabled = true;
    post("/oauth/start", { provider: button.getAttribute("data-oauth-provider"), browser: browser })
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
  function maybeFinish() {
    var message = messageEl();
    var finish = message && message.getAttribute("data-oauth-finish");
    if (!finish || message.__kumiOauthFinishing) return;
    message.__kumiOauthFinishing = true;
    var query = new URLSearchParams(window.location.search);
    var browser = window.sessionStorage.getItem(KEY) || "";
    window.sessionStorage.removeItem(KEY);
    if (!query.get("code") || !query.get("state") || !browser) {
      say(query.get("error") ? "The sign-in was not completed there. You can begin again." : "This sign-in was not begun in this browser. Begin again.");
      return;
    }
    // The code and the state leave the address bar and the history at once.
    window.history.replaceState(null, "", window.location.pathname);
    post(finish, { code: query.get("code"), state: query.get("state"), browser: browser })
      .then(function (answer) {
        if (answer.ok) {
          window.location.assign(message.getAttribute("data-oauth-next") || "/");
          return;
        }
        say(answer.data.message || "That did not work. Begin again.");
      })
      .catch(function () {
        say("The server did not answer. Begin again in a moment.");
      });
  }
  maybeFinish();
  document.addEventListener("kumi:nav", maybeFinish);
})();
