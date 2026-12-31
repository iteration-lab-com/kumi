class TasksController < ApplicationController
  # The change of a task and the board's new version are one transaction. The model then
  # broadcasts the task to the board's open pages, after the commit (`broadcasts_to` in Task).
  def update
    board = task = nil
    Board.transaction do
      board = Board.find(params[:board_id])
      task = board.tasks.find(params[:id])
      task.update!(task_params)
      board.increment!(:version)
    end
    render json: { id: task.id, status: task.status, title: task.title, version: board.version }
  end

  private
    def task_params
      params.expect(task: [ :status, :title ])
    end
end
