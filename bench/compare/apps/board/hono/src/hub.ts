/** Who is watching which board: one set of open event streams per board that has any. */
export type Send = (change: string) => void;

export class Hub {
  private boards = new Map<number, Set<Send>>();

  /** Start receiving the changes of a board. Returns the function that stops it. */
  join(board: number, send: Send): () => void {
    let watchers = this.boards.get(board);
    if (!watchers) this.boards.set(board, (watchers = new Set()));
    watchers.add(send);
    return () => {
      watchers.delete(send);
      if (watchers.size === 0) this.boards.delete(board);
    };
  }

  publish(board: number, change: string) {
    for (const send of this.boards.get(board) ?? []) send(change);
  }
}
