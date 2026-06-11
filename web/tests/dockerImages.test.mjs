import assert from 'node:assert/strict'
import test from 'node:test'

import {
  beginDockerImageDiscovery,
  isCurrentDockerImageRequest,
  shouldLoadDockerImages,
  visibleDockerImages,
} from '../src/utils/dockerImages.ts'

const tagged = {
  repository: 'registry.local/qwen',
  tag: 'latest',
  image: 'registry.local/qwen:latest',
  image_id: 'sha256:abcdef1234567890',
  short_id: 'abcdef123456',
  size: '12.3GB',
  created: '2026-06-10',
  created_since: '1 day ago',
  dangling: false,
}

test('only docker runtime with a selected node loads remote images', () => {
  assert.equal(shouldLoadDockerImages('binary', 'node-1'), false)
  assert.equal(shouldLoadDockerImages('docker', ''), false)
  assert.equal(shouldLoadDockerImages('docker', 'node-1'), true)
})

test('node change clears options but preserves manual image input', () => {
  const next = beginDockerImageDiscovery(
    {
      nodeId: 'node-1',
      image: 'custom.registry/model:v2',
      images: [tagged],
      error: 'old error',
      requestId: 2,
    },
    'node-2',
  )

  assert.equal(next.image, 'custom.registry/model:v2')
  assert.equal(next.nodeId, 'node-2')
  assert.deepEqual(next.images, [])
  assert.equal(next.error, '')
  assert.equal(next.requestId, 3)
})

test('dangling images are hidden from selectable options', () => {
  const dangling = {
    ...tagged,
    repository: '<none>',
    tag: '<none>',
    image: '<none>:<none>',
    dangling: true,
  }

  assert.deepEqual(visibleDockerImages([tagged, dangling]), [tagged])
})

test('stale node response cannot replace current options', () => {
  assert.equal(
    isCurrentDockerImageRequest(
      { nodeId: 'node-1', requestId: 1 },
      { nodeId: 'node-2', requestId: 2 },
    ),
    false,
  )
  assert.equal(
    isCurrentDockerImageRequest(
      { nodeId: 'node-2', requestId: 2 },
      { nodeId: 'node-2', requestId: 2 },
    ),
    true,
  )
})
