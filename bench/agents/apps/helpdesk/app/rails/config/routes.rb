Rails.application.routes.draw do
  get "ping", to: "ping#show"

  resources :tickets, only: %i[ index show create ] do
    resources :replies, only: :create
  end
end
