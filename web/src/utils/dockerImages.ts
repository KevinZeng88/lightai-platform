import type { DockerImage } from '../types'

export interface DockerImageDiscoveryState {
  nodeId: string
  image: string
  images: DockerImage[]
  error: string
  requestId: number
}

export function shouldLoadDockerImages(deployType: string, nodeId: string): boolean {
  return deployType === 'docker' && nodeId.trim().length > 0
}

export function beginDockerImageDiscovery(
  current: DockerImageDiscoveryState,
  nodeId: string,
): DockerImageDiscoveryState {
  return {
    nodeId,
    image: current.image,
    images: [],
    error: '',
    requestId: current.requestId + 1,
  }
}

export function visibleDockerImages(images: DockerImage[]): DockerImage[] {
  return images.filter(image => !image.dangling && image.image !== '<none>:<none>')
}

export function isCurrentDockerImageRequest(
  request: Pick<DockerImageDiscoveryState, 'nodeId' | 'requestId'>,
  current: Pick<DockerImageDiscoveryState, 'nodeId' | 'requestId'>,
): boolean {
  return request.nodeId === current.nodeId && request.requestId === current.requestId
}
