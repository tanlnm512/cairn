export class HttpError extends Error {
  constructor(public readonly status: number, message: string) {
    super(message);
  }
}

export function notFound(what: string): HttpError {
  return new HttpError(404, `${what} not found`);
}

export function forbidden(reason: string): HttpError {
  return new HttpError(403, reason);
}

export function unauthorized(reason: string): HttpError {
  return new HttpError(401, reason);
}

export function unprocessable(field: string, problem: string): HttpError {
  return new HttpError(422, `${field} ${problem}`);
}
