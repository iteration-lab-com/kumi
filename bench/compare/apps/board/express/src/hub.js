const cluster = require("node:cluster");

/**
 * Who is watching which board: one set of open event streams per board that has any.
 *
 * Under src/cluster.js every worker has its own streams. A change made in one worker is sent
 * to the primary, which passes it to the other workers (Node's cluster messages), and each
 * delivers it to the streams it holds.
 */
class Hub {
  constructor() {
    this.boards = new Map();
    if (cluster.isWorker) {
      process.on("message", (message) => {
        if (message?.type === "board-change") this.deliver(message.board, message.change);
      });
    }
  }

  /** Start receiving the changes of a board. Returns the function that stops it. */
  join(board, send) {
    let watchers = this.boards.get(board);
    if (!watchers) this.boards.set(board, (watchers = new Set()));
    watchers.add(send);
    return () => {
      watchers.delete(send);
      if (watchers.size === 0) this.boards.delete(board);
    };
  }

  deliver(board, change) {
    for (const send of this.boards.get(board) ?? []) send(change);
  }

  publish(board, change) {
    this.deliver(board, change);
    if (cluster.isWorker) process.send({ type: "board-change", board, change });
  }
}

module.exports = { Hub };
