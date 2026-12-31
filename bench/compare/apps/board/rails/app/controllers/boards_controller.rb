class BoardsController < ApplicationController
  def show
    @board = Board.find(params[:id])
    @tasks = @board.tasks.with_assignee.order(:id)

    respond_to do |format|
      format.json do
        render json: {
          board: { id: @board.id, name: @board.name, version: @board.version },
          tasks: @tasks.map { |task| { id: task.id, status: task.status, title: task.title, assignee_name: task.assignee_name } }
        }
      end
      format.html
    end
  end
end
