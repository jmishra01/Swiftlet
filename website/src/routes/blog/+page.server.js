import { listPosts } from '../../blog/blog.js';

export function load() {
	return { posts: listPosts() };
}
