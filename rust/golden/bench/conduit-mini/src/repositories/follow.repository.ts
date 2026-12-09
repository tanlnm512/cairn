import { table } from "../lib/db";

interface FollowRecord {
  followerId: number;
  followeeId: number;
}

function follows(): FollowRecord[] {
  return table("follows") as unknown as FollowRecord[];
}

export function isFollowing(followerId: number, followeeId: number): boolean {
  return follows().some((f) => f.followerId === followerId && f.followeeId === followeeId);
}

export function insertFollow(followerId: number, followeeId: number): void {
  follows().push({ followerId, followeeId });
}
