# Slice: board

`GET /board`, table `board_cards`. A Kanban board that everyone who has it open sees change at the same moment. Read [SPEC.md](../SPEC.md) first.

## The page

- Title: Board.
- The form `board-create-form`: `title` (required). A new card starts in the first column.
- Three columns beside each other, each a `card`:

| Column | `data-testid` | Its number of cards |
|---|---|---|
| To do | `board-column-todo` | `board-count-todo` |
| Doing | `board-column-doing` | `board-count-doing` |
| Done | `board-column-done` | `board-count-done` |

- A card is `data-testid="board-card"` inside its column: the title, and a button for each neighbouring column:

| In | Buttons |
|---|---|
| To do | `card-move-doing` (right) |
| Doing | `card-move-todo` (left), `card-move-done` (right) |
| Done | `card-move-doing` (left) |

## Behaviour

- Moving a card takes it out of one column and into the other, updates both numbers, and lasts.
- **The board is live.** With the board open in two tabs, a card created or moved in one appears in the right column of the other within 3 seconds, numbers included. The server pushes the change (server-sent events, a WebSocket or what the framework has for it); the other tab is not reloaded and does not poll. A tab that lost its connection catches up when it is back.
- What someone is typing into the form is not lost when a change comes in.
- A blank title is refused as SPEC.md says; a move to a column that does not exist too.

## Checked in the browser

Ada creates two cards; both are in To do and counted. One goes right, right and left, the numbers follow, and it is still in Doing after a reload. Then a second tab opens the board and is left alone: a card created in the first tab appears in it, and moves in it when it is moved in the first, each within 3.5 seconds of the click. The time of the move is reported.
