# Twenty to a page, with `?page=N`. A page that is not a number from 1 to the last is not found.
module Paginated
  extend ActiveSupport::Concern

  PER_PAGE = 20

  private
    # Sets @page and @pages for the views and returns that page of the relation.
    def paginate(relation, total:)
      @pages = [ total.fdiv(PER_PAGE).ceil, 1 ].max
      @page = page_number
      raise ActiveRecord::RecordNotFound unless @page&.between?(1, @pages)

      relation.limit(PER_PAGE).offset((@page - 1) * PER_PAGE)
    end

    def page_number
      page = params[:page]
      return 1 if page.nil?

      page.to_i if page.is_a?(String) && page.match?(/\A\d+\z/)
    end
end
