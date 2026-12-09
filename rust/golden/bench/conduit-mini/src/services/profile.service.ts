import { findUserByUsername, UserRecord } from "../repositories/user.repository";
import { insertFollow, isFollowing } from "../repositories/follow.repository";
import { notFound, unprocessable } from "../lib/errors";

export interface ProfileView {
  username: string;
  bio: string;
  image: string | null;
  following: boolean;
}

function toProfileView(user: UserRecord, following: boolean): ProfileView {
  return { username: user.username, bio: user.bio, image: user.image, following };
}

export function followProfile(followerId: number, username: string): ProfileView {
  const target = findUserByUsername(username);
  if (!target) {
    throw notFound("profile");
  }
  if (target.id === followerId) {
    throw unprocessable("profile", "cannot follow yourself");
  }
  if (!isFollowing(followerId, target.id)) {
    insertFollow(followerId, target.id);
  }
  return toProfileView(target, true);
}
