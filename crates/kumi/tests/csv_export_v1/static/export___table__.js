// The Download button of /export/__table__. The server answers the file in pieces of five
// hundred rows (so no request reads the table whole, and none runs long); this puts the
// pieces together and hands the browser one file. The quoting of every cell, and the
// apostrophe before one a spreadsheet would run as a formula, are the server's: nothing here
// looks inside a piece.
(function () {
  var message = document.getElementById("csv-export-message");
  function say(text) {
    if (!message) return;
    message.hidden = false;
    message.textContent = text;
  }
  document.querySelectorAll("[data-csv-export]").forEach(function (button) {
    button.addEventListener("click", function () {
      var path = button.getAttribute("data-csv-export");
      var pieces = [];
      var rows = 0;
      button.disabled = true;
      function piece(after) {
        var address = after === null ? path : path + "?after=" + encodeURIComponent(after);
        return fetch(address, { headers: { accept: "application/json" } })
          .then(function (answer) {
            if (!answer.ok) throw new Error("status " + answer.status);
            return answer.json();
          })
          .then(function (data) {
            pieces.push(data.csv);
            rows += data.rows;
            say(rows + " rows so far");
            if (typeof data.next === "number") return piece(data.next);
          });
      }
      piece(null)
        .then(function () {
          // The mark at the beginning tells Excel that the file is UTF-8.
          var file = new Blob(["\ufeff"].concat(pieces), { type: "text/csv;charset=utf-8" });
          var link = document.createElement("a");
          link.href = URL.createObjectURL(file);
          link.download = button.getAttribute("data-csv-name") || "export.csv";
          document.body.appendChild(link);
          link.click();
          link.remove();
          URL.revokeObjectURL(link.href);
          button.disabled = false;
          say(rows + " rows downloaded");
        })
        .catch(function () {
          button.disabled = false;
          say("The download did not finish. Try again in a moment.");
        });
    });
  });
})();
