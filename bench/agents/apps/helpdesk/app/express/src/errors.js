/** A request the app refuses: throw one anywhere in a handler, and `app.js` answers with it. In a transaction it also undoes it. */
class Refusal extends Error {
  constructor(status, error, message) {
    super(message);
    this.status = status;
    this.error = error;
  }
}

const invalid = (message) => new Refusal(422, "invalid", message);
const unauthorized = () => new Refusal(401, "unauthorized", "Sign in to continue.");
const forbidden = () => new Refusal(403, "forbidden", "You may not do this.");
const notFound = () => new Refusal(404, "not_found", "Not found.");
const conflict = (error, message) => new Refusal(409, error, message);

module.exports = { Refusal, invalid, unauthorized, forbidden, notFound, conflict };
