class TagsController < ApplicationController
  include Paginated

  def show
    @tag = Tag.find_by!(slug: params[:slug])
    @count = @tag.article_tags.count
    @articles = paginate(@tag.articles.cards.order(id: :desc), total: @count)
  end
end
