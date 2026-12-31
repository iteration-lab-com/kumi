Rails.application.routes.draw do
  get "ping", to: "ping#show"

  resources :invoices, only: %i[ index show ] do
    resources :lines, only: :create
  end
end
