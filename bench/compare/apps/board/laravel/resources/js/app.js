import Echo from 'laravel-echo';

// The board page follows its board: every change arrives as a `task.changed` event on the
// channel `board.<id>` with the task's id, status and title. The task's item gets the new title
// and moves to the list of its status, where it is put in order of id.
const board = document.querySelector('[data-board]');

if (board) {
    window.Echo = new Echo({ broadcaster: 'mercure' });

    window.Echo.channel(`board.${board.dataset.board}`).listen('.task.changed', (task) => {
        const item = document.getElementById(`task-${task.id}`);
        const list = board.querySelector(`[data-status="${task.status}"]`);
        if (!item || !list) return;

        item.querySelector('.title').textContent = task.title;
        if (item.parentElement !== list) {
            const after = [...list.children].find((other) => Number(other.id.slice(5)) > task.id);
            list.insertBefore(item, after ?? null);
        }
    });
}
