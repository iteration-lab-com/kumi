import cluster from "node:cluster";

type Send = (change: string) => void;

/**
 * Who is watching which board: one set of open event streams per board that has any.
 *
 * Under cluster.mjs every worker has its own streams. A change made in one worker is sent to the
 * primary, which passes it to the other workers (Node's cluster messages), and each delivers it to
 * the streams it holds.
 */
const boards = new Map<number, Set<Send>>();

function deliver(board: number, change: string) {
  for (const send of boards.get(board) ?? []) send(change);
}

if (cluster.isWorker) {
  process.on("message", (message: { type?: string; board: number; change: string } | null) => {
    if (message?.type === "board-change") deliver(message.board, message.change);
  });
}

/** Start receiving the changes of a board. Returns the function that stops it. */
export function join(board: number, send: Send) {
  let watchers = boards.get(board);
  if (!watchers) boards.set(board, (watchers = new Set()));
  watchers.add(send);
  return () => {
    watchers.delete(send);
    if (watchers.size === 0) boards.delete(board);
  };
}

/** Tell every open page of a board, in this worker and in the others. */
export function publish(board: number, change: string) {
  deliver(board, change);
  if (cluster.isWorker) process.send?.({ type: "board-change", board, change });
}
