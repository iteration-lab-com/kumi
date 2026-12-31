/** The JSON error answers of the Route Handlers. */
export const unauthorized = () => Response.json({ error: "unauthorized", message: "Sign in to continue." }, { status: 401 });
export const notFound = () => Response.json({ error: "not_found", message: "Not found." }, { status: 404 });
export const invalid = (message: string) => Response.json({ error: "invalid", message }, { status: 422 });
export const taken = () => Response.json({ error: "taken", message: "That email address already has an account." }, { status: 409 });
