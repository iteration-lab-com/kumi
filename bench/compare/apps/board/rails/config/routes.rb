Rails.application.routes.draw do
  get "ping", to: "ping#show"

  resources :boards, only: :show do
    # A change of a task: the SPEC's verb is POST on the task's own path.
    post "tasks/:id", to: "tasks#update", as: :task
  end
end
