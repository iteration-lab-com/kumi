class ArticlesController < ApplicationController
  include Paginated

  def index
    @articles = paginate(Article.cards.order(id: :desc), total: Article.count)
  end

  def show
    @article = Article.find_by!(slug: params[:slug])
    @more = Article.where(author_id: @article.author_id).where.not(id: @article.id).order(id: :desc).limit(5).select(:id, :slug, :title)
  end
end
