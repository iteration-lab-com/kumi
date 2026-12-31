class ApplicationController < ActionController::Base
  # Only allow modern browsers supporting webp images, web push, badges, import maps, CSS nesting, and CSS :has.
  allow_browser versions: :modern

  # Changes to the importmap will invalidate the etag for HTML responses
  stale_when_importmap_changes

  # An article, a tag or a page that does not exist: a page in the layout, not the static public/404.html.
  rescue_from ActiveRecord::RecordNotFound do
    render "errors/show", status: :not_found, locals: { title: "Not found", message: "This page does not exist." }
  end
end
