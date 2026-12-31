// The form on /api-keys. A key is in the answer to the request that makes it and nowhere
// else, and a plain form post is answered with a redirect, which cannot carry it. So the
// form is sent from here, and the key is shown from the answer. Without this script the
// form makes nothing.
(function () {
  if (window.__kumiApiKeys) return;
  window.__kumiApiKeys = true;
  document.addEventListener("submit", function (event) {
    var form = event.target;
    if (!form || form.id !== "new-api-key") return;
    var shown = document.getElementById("new-api-key-shown");
    if (!shown) return;
    event.preventDefault();
    fetch(form.getAttribute("data-create"), {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json" },
      body: JSON.stringify({ name: form.elements.name.value }),
    })
      .then(function (answer) {
        return answer.json().then(function (data) {
          return { ok: answer.ok, data: data };
        });
      })
      .then(function (answer) {
        shown.hidden = false;
        shown.querySelector("code").textContent = answer.ok ? answer.data.key : answer.data.message || "The key could not be made.";
        if (answer.ok) form.reset();
      })
      .catch(function () {
        shown.hidden = false;
        shown.querySelector("code").textContent = "The key could not be made: the server did not answer.";
      });
  });
})();
