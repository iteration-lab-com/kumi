class SearchController < ApplicationController
  MAX_QUERY_LENGTH = 40 # bench-edit

  def show
    @q = params[:q].is_a?(String) ? params[:q].gsub(/\A +| +\z/, "").downcase : ""
    unless @q.length.between?(1, MAX_QUERY_LENGTH) && @q.match?(/\A[a-z0-9 ]+\z/)
      return render "errors/show", status: :unprocessable_content, locals: { title: "Invalid", message: "Search for 1 to 40 letters, digits and spaces." }
    end

    @articles = Article.cards.title_starting_with(@q).order(:title_key, :id).limit(20)
  end
end
